use gpui_kit::{
    AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    KeyDownEvent, MouseButton, ParentElement as _, Render, SharedString, Styled as _, Subscription,
    Window,
    assets::IconName,
    component::{
        Disableable as _, Icon, IconName as ComponentIconName, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputState},
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
        scroll::ScrollableElement as _,
    },
    div, px,
};
use zql_core::{
    ColumnInfo, FilterLogic, FilterOperator, SortDirection, TableFilterRule, TableQuery,
    TableSortRule,
};
use zql_ui_shell::{
    AppState, DRAWER_FORM_WIDTH, FONT_LG, FONT_MD, FONT_SM, ICON_MD, SPACE_LG, SPACE_MD, SPACE_SM,
    SPACE_XL, SPACE_XS, ThemeTokens, shortcuts::CloseModal,
};
use std::sync::Arc;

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

/// Localized zh-CN label for each of the 14 filter operators.
pub fn filter_operator_label(op: FilterOperator) -> &'static str {
    match op {
        FilterOperator::Eq => "等于 (=)",
        FilterOperator::Ne => "不等于 (!=)",
        FilterOperator::Contains => "包含 (LIKE)",
        FilterOperator::NotContains => "不包含 (NOT LIKE)",
        FilterOperator::StartsWith => "前缀匹配",
        FilterOperator::EndsWith => "后缀匹配",
        FilterOperator::Gt => "大于 (>)",
        FilterOperator::Gte => "大于等于 (>=)",
        FilterOperator::Lt => "小于 (<)",
        FilterOperator::Lte => "小于等于 (<=)",
        FilterOperator::Between => "区间 (BETWEEN)",
        FilterOperator::In => "集合 (IN)",
        FilterOperator::IsNull => "为空 (IS NULL)",
        FilterOperator::IsNotNull => "非空 (IS NOT NULL)",
    }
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
    raw.split([',', '，', '\n'])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

struct DraftFilterRow {
    id: usize,
    column: String,
    operator: FilterOperator,
    value_input: Entity<InputState>,
    second_value_input: Entity<InputState>,
}

#[derive(Clone, Debug)]
struct DraftSortRow {
    id: usize,
    column: String,
    direction: SortDirection,
}

/// Callback invoked when the user applies a query from `TableQueryBuilderDrawer`.
pub type OnApplyQuery = Arc<dyn Fn(TableQuery, &mut Window, &mut gpui_kit::App) + 'static>;
/// Callback invoked when the drawer requests to close.
pub type OnCloseDrawer = Arc<dyn Fn(&mut Window, &mut gpui_kit::App) + 'static>;

/// 480px slide-over query builder drawer supporting `AND`/`OR` logic, all 14 `FilterOperator`s,
/// and multi-column `ASC`/`DESC` sorting.
pub struct TableQueryBuilderDrawer {
    app_state: Entity<AppState>,
    focus_handle: Option<FocusHandle>,
    was_open: bool,
    open: bool,
    columns: Vec<String>,
    filter_logic: FilterLogic,
    filters: Vec<DraftFilterRow>,
    sorts: Vec<DraftSortRow>,
    next_row_id: usize,
    on_apply: Option<OnApplyQuery>,
    on_close: Option<OnCloseDrawer>,
    _app_state_sub: Option<Subscription>,
}

impl TableQueryBuilderDrawer {
    pub fn new(app_state: Entity<AppState>) -> Self {
        Self {
            app_state,
            focus_handle: None,
            was_open: false,
            open: false,
            columns: Vec::new(),
            filter_logic: FilterLogic::And,
            filters: Vec::new(),
            sorts: Vec::new(),
            next_row_id: 1,
            on_apply: None,
            on_close: None,
            _app_state_sub: None,
        }
    }

    pub(crate) fn ensure_app_state_observed(&mut self, cx: &mut Context<Self>) {
        if self._app_state_sub.is_none() {
            self._app_state_sub = Some(cx.observe(&self.app_state, |_, _, cx| cx.notify()));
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
        self.columns = columns.iter().map(|c| c.name.clone()).collect();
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
            let value_input = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("筛选值...")
                    .default_value(initial_val)
            });
            let second_value_input = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("结束值...")
                    .default_value(initial_second)
            });
            self.filters.push(DraftFilterRow {
                id,
                column: rule.column.clone(),
                operator: rule.operator,
                value_input,
                second_value_input,
            });
        }

        for sort in &query.sorts {
            let id = self.alloc_id();
            self.sorts.push(DraftSortRow {
                id,
                column: sort.column.clone(),
                direction: sort.direction,
            });
        }

        self.open = true;
        cx.notify();
    }

    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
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

    fn add_filter_rule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let default_col = self.columns.first().cloned().unwrap_or_default();
        let id = self.alloc_id();
        let value_input = cx.new(|cx| InputState::new(window, cx).placeholder("筛选值..."));
        let second_value_input = cx.new(|cx| InputState::new(window, cx).placeholder("结束值..."));
        self.filters.push(DraftFilterRow {
            id,
            column: default_col,
            operator: FilterOperator::Eq,
            value_input,
            second_value_input,
        });
        cx.notify();
    }

    fn remove_filter_rule(&mut self, id: usize, cx: &mut Context<Self>) {
        self.filters.retain(|r| r.id != id);
        cx.notify();
    }

    fn add_sort_rule(&mut self, cx: &mut Context<Self>) {
        let default_col = self
            .columns
            .iter()
            .find(|c| !self.sorts.iter().any(|s| &s.column == *c))
            .or_else(|| self.columns.first())
            .cloned()
            .unwrap_or_default();
        let id = self.alloc_id();
        self.sorts.push(DraftSortRow {
            id,
            column: default_col,
            direction: SortDirection::Asc,
        });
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
        let tokens = self.app_state.read(cx).tokens();
        let columns = self.columns.clone();
        let entity = cx.entity().clone();

        // Filter logic toggle (AND / OR) — neutral light pills
        let is_and = self.filter_logic == FilterLogic::And;
        let hover_bg = ThemeTokens::color(tokens.surface_hover);
        let active_bg = ThemeTokens::color(tokens.surface_active);
        let logic_toggle = div()
            .flex()
            .items_center()
            .gap(px(SPACE_SM))
            .child(
                div()
                    .text_size(px(FONT_SM))
                    .text_color(ThemeTokens::color(tokens.text_secondary))
                    .child("条件组合逻辑"),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .child(
                        div()
                            .id("qb-logic-and")
                            .px(px(SPACE_MD))
                            .py(px(SPACE_XS))
                            .rounded(ThemeTokens::radius_md())
                            .cursor_pointer()
                            .text_size(px(FONT_SM))
                            .font_weight(if is_and {
                                gpui_kit::FontWeight::MEDIUM
                            } else {
                                gpui_kit::FontWeight::NORMAL
                            })
                            .bg(if is_and {
                                active_bg
                            } else {
                                ThemeTokens::transparent()
                            })
                            .text_color(ThemeTokens::color(if is_and {
                                tokens.text
                            } else {
                                tokens.text_secondary
                            }))
                            .hover(move |s| s.bg(if is_and { active_bg } else { hover_bg }))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.filter_logic = FilterLogic::And;
                                    cx.notify();
                                }),
                            )
                            .child("满足全部 (AND)"),
                    )
                    .child(
                        div()
                            .id("qb-logic-or")
                            .px(px(SPACE_MD))
                            .py(px(SPACE_XS))
                            .rounded(ThemeTokens::radius_md())
                            .cursor_pointer()
                            .text_size(px(FONT_SM))
                            .font_weight(if !is_and {
                                gpui_kit::FontWeight::MEDIUM
                            } else {
                                gpui_kit::FontWeight::NORMAL
                            })
                            .bg(if !is_and {
                                active_bg
                            } else {
                                ThemeTokens::transparent()
                            })
                            .text_color(ThemeTokens::color(if !is_and {
                                tokens.text
                            } else {
                                tokens.text_secondary
                            }))
                            .hover(move |s| s.bg(if !is_and { active_bg } else { hover_bg }))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.filter_logic = FilterLogic::Or;
                                    cx.notify();
                                }),
                            )
                            .child("满足任一 (OR)"),
                    ),
            );

        // Filter rows (hairline-separated, no redundant boxed cards)
        let filter_cards = self.filters.iter().enumerate().map(|(idx, row)| {
            let row_id = row.id;
            let col_label: SharedString = if row.column.is_empty() {
                "选择列".into()
            } else {
                row.column.clone().into()
            };
            let op_label: SharedString = filter_operator_label(row.operator).into();
            let arity = filter_operator_arity(row.operator);

            let cols_for_menu = columns.clone();
            let ent_col = entity.clone();
            let ent_op = entity.clone();

            let mut card = div()
                .py(px(SPACE_MD))
                .border_b_1()
                .border_color(ThemeTokens::color(tokens.border_subtle))
                .flex()
                .flex_col()
                .gap(px(SPACE_MD))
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
                                .gap(px(SPACE_SM))
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .child(
                                    Button::new(("qb-fcol", row_id))
                                        .ghost()
                                        .xsmall()
                                        .label(col_label)
                                        .dropdown_caret(true)
                                        .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                                            menu = menu.min_w(px(180.0)).max_h(px(260.0)).scrollable(true);
                                            for c in &cols_for_menu {
                                                let c_val = c.clone();
                                                let e = ent_col.clone();
                                                menu = menu.item(PopupMenuItem::new(c.clone()).on_click(
                                                    move |_, _, cx| {
                                                        e.update(cx, |this, cx| {
                                                            if let Some(r) = this.filters.iter_mut().find(|r| r.id == row_id) {
                                                                r.column = c_val.clone();
                                                                cx.notify();
                                                            }
                                                        });
                                                    },
                                                ));
                                            }
                                            menu
                                        }),
                                )
                                .child(
                                    Button::new(("qb-fop", row_id))
                                        .ghost()
                                        .xsmall()
                                        .label(op_label)
                                        .dropdown_caret(true)
                                        .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                                            menu = menu.min_w(px(180.0)).max_h(px(320.0)).scrollable(true);
                                            for &op in ALL_FILTER_OPERATORS {
                                                let e = ent_op.clone();
                                                menu = menu.item(
                                                    PopupMenuItem::new(filter_operator_label(op)).on_click(
                                                        move |_, _, cx| {
                                                            e.update(cx, |this, cx| {
                                                                if let Some(r) = this.filters.iter_mut().find(|r| r.id == row_id) {
                                                                    r.operator = op;
                                                                    cx.notify();
                                                                }
                                                            });
                                                        },
                                                    ),
                                                );
                                            }
                                            menu
                                        }),
                                ),
                        )
                        .child(
                            Button::new(("qb-fdel", idx))
                                .ghost()
                                .xsmall()
                                .icon(IconName::Trash)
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
                            .child("此操作符无需输入比较值"),
                    );
                }
                FilterValueArity::Single => {
                    card = card.child(Input::new(&row.value_input).small());
                }
                FilterValueArity::Between => {
                    card = card.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_SM))
                            .child(div().flex_1().min_w_0().child(Input::new(&row.value_input).small()))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_muted))
                                    .child("至"),
                            )
                            .child(div().flex_1().min_w_0().child(Input::new(&row.second_value_input).small())),
                    );
                }
                FilterValueArity::List => {
                    card = card
                        .child(Input::new(&row.value_input).small())
                        .child(
                            div()
                                .text_size(px(FONT_SM))
                                .text_color(ThemeTokens::color(tokens.text_muted))
                                .child("多个值请使用英文逗号 `,` 分隔"),
                        );
                }
            }
            card
        });

        // Sort rows (hairline-separated)
        let sort_count = self.sorts.len();
        let sort_cards = self.sorts.iter().enumerate().map(|(idx, sort)| {
            let row_id = sort.id;
            let col_label: SharedString = if sort.column.is_empty() {
                "选择排序列".into()
            } else {
                sort.column.clone().into()
            };
            let is_asc = sort.direction == SortDirection::Asc;
            let cols_for_menu = columns.clone();
            let ent_col = entity.clone();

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
                        .flex()
                        .items_center()
                        .gap(px(SPACE_SM))
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(FONT_SM))
                                .text_color(ThemeTokens::color(tokens.text_muted))
                                .child(format!("#{}", idx + 1)),
                        )
                        .child(
                            Button::new(("qb-scol", row_id))
                                .ghost()
                                .xsmall()
                                .label(col_label)
                                .dropdown_caret(true)
                                .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                                    menu = menu.min_w(px(180.0)).max_h(px(260.0)).scrollable(true);
                                    for c in &cols_for_menu {
                                        let c_val = c.clone();
                                        let e = ent_col.clone();
                                        menu = menu.item(PopupMenuItem::new(c.clone()).on_click(
                                            move |_, _, cx| {
                                                e.update(cx, |this, cx| {
                                                    if let Some(s) = this.sorts.iter_mut().find(|s| s.id == row_id) {
                                                        s.column = c_val.clone();
                                                        cx.notify();
                                                    }
                                                });
                                            },
                                        ));
                                    }
                                    menu
                                }),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_XS))
                        .child(
                            Button::new(("qb-sdir", row_id))
                                .ghost()
                                .xsmall()
                                .icon(if is_asc { IconName::ArrowUp } else { IconName::ArrowDown })
                                .label(if is_asc { "ASC 升序" } else { "DESC 降序" })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(s) = this.sorts.iter_mut().find(|s| s.id == row_id) {
                                        s.direction = if s.direction == SortDirection::Asc {
                                            SortDirection::Desc
                                        } else {
                                            SortDirection::Asc
                                        };
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(
                            Button::new(("qb-sup", row_id))
                                .ghost()
                                .xsmall()
                                .icon(IconName::ChevronUp)
                                .disabled(idx == 0)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.move_sort_rule(idx, -1, cx);
                                })),
                        )
                        .child(
                            Button::new(("qb-sdown", row_id))
                                .ghost()
                                .xsmall()
                                .icon(IconName::ChevronDown)
                                .disabled(idx + 1 >= sort_count)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.move_sort_rule(idx, 1, cx);
                                })),
                        )
                        .child(
                            Button::new(("qb-sdel", row_id))
                                .ghost()
                                .xsmall()
                                .icon(IconName::Trash)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.remove_sort_rule(row_id, cx);
                                })),
                        ),
                )
        });

        div()
            .id("table-query-builder-backdrop")
            .absolute()
            .inset_0()
            .track_focus(&fh)
            .on_action(cx.listener(|this, _: &CloseModal, window, cx| this.close(window, cx)))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close(window, cx);
                }
            }))
            .bg(tokens.overlay_scrim())
            .flex()
            .justify_end()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.close(window, cx)),
            )
            .child(
                div()
                    .id("table-query-builder-drawer")
                    .w(px(DRAWER_FORM_WIDTH))
                    .h_full()
                    .bg(ThemeTokens::color(tokens.surface_raised))
                    .border_l_1()
                    .border_color(ThemeTokens::color(tokens.border))
                    .shadow(tokens.popover_shadow())
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    // Header
                    .child(
                        div()
                            .flex_shrink_0()
                            .px(px(SPACE_XL))
                            .py(px(SPACE_LG))
                            .border_b_1()
                            .border_color(ThemeTokens::color(tokens.border))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_MD))
                                    .child(
                                        Icon::new(IconName::ListFilter)
                                            .size(px(ICON_MD))
                                            .text_color(ThemeTokens::color(tokens.text_secondary)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(FONT_LG))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child("筛选与排序构建器"),
                                    ),
                            )
                            .child(
                                Button::new("qb-close-btn")
                                    .ghost()
                                    .xsmall()
                                    .icon(ComponentIconName::Close)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.close(window, cx);
                                    })),
                            ),
                    )
                    // Scrollable Body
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
                                    // Filter Section
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(SPACE_MD))
                                            .child(
                                                div()
                                                    .pb(px(SPACE_SM))
                                                    .border_b_1()
                                                    .border_color(ThemeTokens::color(tokens.border))
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .child(
                                                        div()
                                                            .text_size(px(FONT_MD))
                                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                            .text_color(ThemeTokens::color(tokens.text))
                                                            .child(format!("筛选条件 ({})", self.filters.len())),
                                                    )
                                                    .child(
                                                        Button::new("qb-add-filter")
                                                            .ghost()
                                                            .xsmall()
                                                            .icon(IconName::Plus)
                                                            .label("添加筛选")
                                                            .disabled(self.columns.is_empty())
                                                            .on_click(cx.listener(|this, _, window, cx| {
                                                                this.add_filter_rule(window, cx);
                                                            })),
                                                    ),
                                            )
                                            .child(logic_toggle)
                                            .child(div().flex().flex_col().children(filter_cards)),
                                    )
                                    // Sort Section
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(SPACE_MD))
                                            .child(
                                                div()
                                                    .pb(px(SPACE_SM))
                                                    .border_b_1()
                                                    .border_color(ThemeTokens::color(tokens.border))
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .child(
                                                        div()
                                                            .text_size(px(FONT_MD))
                                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                            .text_color(ThemeTokens::color(tokens.text))
                                                            .child(format!("多列排序 ({})", self.sorts.len())),
                                                    )
                                                    .child(
                                                        Button::new("qb-add-sort")
                                                            .ghost()
                                                            .xsmall()
                                                            .icon(IconName::Plus)
                                                            .label("添加排序")
                                                            .disabled(self.columns.is_empty())
                                                            .on_click(cx.listener(|this, _, _, cx| {
                                                                this.add_sort_rule(cx);
                                                            })),
                                                    ),
                                            )
                                            .child(div().flex().flex_col().children(sort_cards)),
                                    ),
                            ),
                    )
                    // Footer
                    .child(
                        div()
                            .flex_shrink_0()
                            .px(px(SPACE_XL))
                            .py(px(SPACE_LG))
                            .border_t_1()
                            .border_color(ThemeTokens::color(tokens.border))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                Button::new("qb-reset-btn")
                                    .ghost()
                                    .small()
                                    .label("重置全部")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.reset_all(cx);
                                    })),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_MD))
                                    .child(
                                        Button::new("qb-cancel-btn")
                                            .ghost()
                                            .small()
                                            .label("取消")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.close(window, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("qb-apply-btn")
                                            .primary()
                                            .small()
                                            .icon(IconName::Check)
                                            .label("应用查询")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.apply(window, cx);
                                            })),
                                    ),
                            ),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_14_filter_operators_are_covered_with_arity_and_labels() {
        assert_eq!(ALL_FILTER_OPERATORS.len(), 14);
        assert_eq!(filter_operator_arity(FilterOperator::IsNull), FilterValueArity::None);
        assert_eq!(filter_operator_arity(FilterOperator::IsNotNull), FilterValueArity::None);
        assert_eq!(filter_operator_arity(FilterOperator::Between), FilterValueArity::Between);
        assert_eq!(filter_operator_arity(FilterOperator::In), FilterValueArity::List);
        assert_eq!(filter_operator_arity(FilterOperator::Contains), FilterValueArity::Single);
        for &op in ALL_FILTER_OPERATORS {
            assert!(!filter_operator_label(op).is_empty());
        }
    }

    #[test]
    fn parse_in_values_splits_english_chinese_commas_and_newlines() {
        let vals = parse_in_values("1, 2，3\n 4 , ");
        assert_eq!(vals, vec!["1", "2", "3", "4"]);
    }
}
