use crate::{
    primitives::{
        ErrorBanner, PanelEmpty, PanelLoading, env_badge, key_badge, matched_text,
        readonly_badge, status_dot,
    },
    state::{
        AppState, CatalogObjectItem, DocumentTab, DocumentTabId, LeftDockMode, SchemaCatalog,
        TableColumnCacheKey, WorkbenchEvent,
    },
    theme::{FONT_SM, FONT_XS, ThemeTokens},
};
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Render, SharedString,
    Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputEvent, InputState},
        menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem},
        scroll::ScrollableElement as _,
    },
    div, px,
};
use std::collections::HashSet;
use zql_core::{Environment, ManagementSection, SchemaObjectKind};
use zql_store::ObjectRef;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExplorerFilterTab {
    All,
    Favorites,
    Recent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum ExplorerObjectKind {
    #[default]
    Tables,
    Views,
    MaterializedViews,
    Sequences,
    Triggers,
    Procedures,
    Functions,
}

impl ExplorerObjectKind {
    pub const ALL: [Self; 7] = [
        Self::Tables,
        Self::Views,
        Self::MaterializedViews,
        Self::Sequences,
        Self::Triggers,
        Self::Procedures,
        Self::Functions,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Tables => "表",
            Self::Views => "视图",
            Self::MaterializedViews => "物化视图",
            Self::Sequences => "序列",
            Self::Triggers => "触发器",
            Self::Procedures => "存储过程",
            Self::Functions => "函数",
        }
    }

    pub fn group_heading(self) -> &'static str {
        match self {
            Self::Tables => "TABLES",
            Self::Views => "VIEWS",
            Self::MaterializedViews => "MAT VIEWS",
            Self::Sequences => "SEQUENCES",
            Self::Triggers => "TRIGGERS",
            Self::Procedures => "PROCEDURES",
            Self::Functions => "FUNCTIONS",
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            Self::Tables => IconName::Table2,
            Self::Views | Self::MaterializedViews => IconName::Eye,
            Self::Sequences => IconName::Hash,
            Self::Triggers => IconName::Zap,
            Self::Procedures | Self::Functions => IconName::Code,
        }
    }

    pub fn items(self, cat: &SchemaCatalog) -> &[CatalogObjectItem] {
        match self {
            Self::Tables => &cat.tables,
            Self::Views => &cat.views,
            Self::MaterializedViews => &cat.materialized_views,
            Self::Sequences => &cat.sequences,
            Self::Triggers => &cat.triggers,
            Self::Procedures => &cat.procedures,
            Self::Functions => &cat.functions,
        }
    }
}

/// Zed × Winc collapsible left dock hosting:
/// - `LeftDockMode::Explorer`: 32px schema/action bar + single-row filter + collapsible multi-group object tree (`24px` rows)
/// - `LeftDockMode::Connections`: fast connection switcher list with env/RO badges & favorites
pub struct ResourceExplorerView {
    app_state: Entity<AppState>,
    search_input: Entity<InputState>,
    conn_search_input: Entity<InputState>,
    expanded_kinds: HashSet<ExplorerObjectKind>,
    expanded_tables: HashSet<TableColumnCacheKey>,
    filter_tab: ExplorerFilterTab,
    _subscriptions: Vec<Subscription>,
}

impl ResourceExplorerView {
    pub fn new(
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("过滤对象名...")
                .clean_on_escape()
        });
        let conn_search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("过滤连接...")
                .clean_on_escape()
        });
        let input_sub = cx.subscribe_in(&search_input, window, |this, input, ev: &InputEvent, _, cx| {
            match ev {
                InputEvent::Change => {
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    let kw = input.read(cx).value().trim().to_string();
                    let (cid_opt, sc, should_server_search) = {
                        let st = this.app_state.read(cx);
                        let cat = st.active_catalog();
                        let server_mode = cat.is_some_and(|c| c.has_more || !c.loaded_keyword.is_empty());
                        (st.active_connection_id, st.explorer_schema.clone(), server_mode)
                    };
                    if should_server_search && let Some(cid) = cid_opt {
                        this.app_state.update(cx, |_, cx| {
                            cx.emit(WorkbenchEvent::LoadMoreExplorerObjects {
                                connection_id: cid,
                                schema: sc,
                                keyword: kw,
                                page: 0,
                            });
                        });
                    }
                }
                _ => {}
            }
        });
        let conn_sub =
            cx.subscribe_in(&conn_search_input, window, |_, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            });
        let app_obs = cx.observe(&app_state, |_, _, cx| cx.notify());

        let mut expanded_kinds = HashSet::new();
        expanded_kinds.insert(ExplorerObjectKind::Tables);
        expanded_kinds.insert(ExplorerObjectKind::Views);

        Self {
            app_state,
            search_input,
            conn_search_input,
            expanded_kinds,
            expanded_tables: HashSet::new(),
            filter_tab: ExplorerFilterTab::All,
            _subscriptions: vec![input_sub, conn_sub, app_obs],
        }
    }

    fn toggle_kind_group(&mut self, kind: ExplorerObjectKind, cx: &mut Context<Self>) {
        if !self.expanded_kinds.remove(&kind) {
            self.expanded_kinds.insert(kind);
        }
        cx.notify();
    }

    fn toggle_table_columns(
        &mut self,
        connection_id: i64,
        schema: Option<String>,
        table: &str,
        cx: &mut Context<Self>,
    ) {
        let key = TableColumnCacheKey::new(connection_id, schema.clone(), table);
        if !self.expanded_tables.remove(&key) {
            self.expanded_tables.insert(key.clone());
            let need_fetch = self
                .app_state
                .read(cx)
                .explorer_table_columns
                .get(&key)
                .is_none_or(|e| e.error.is_some());
            if need_fetch {
                let tbl_name = table.to_string();
                self.app_state.update(cx, |_, cx| {
                    cx.emit(WorkbenchEvent::LoadExplorerTableColumns {
                        connection_id,
                        schema,
                        table: tbl_name,
                    });
                });
            }
        }
        cx.notify();
    }

    fn collapse_all_groups(&mut self, cx: &mut Context<Self>) {
        self.expanded_kinds.clear();
        self.expanded_tables.clear();
        cx.notify();
    }

    fn expand_all_groups(&mut self, cx: &mut Context<Self>) {
        for k in ExplorerObjectKind::ALL {
            self.expanded_kinds.insert(k);
        }
        cx.notify();
    }

    fn open_item_primary(&self, item: &CatalogObjectItem, cx: &mut Context<Self>) {
        let obj_ref = ObjectRef {
            connection_id: item.connection_id,
            schema_name: item.schema.clone(),
            object_name: item.name.clone(),
            object_type: item.object_type.clone(),
        };
        let tab = if let Some(kind) = item.kind {
            DocumentTab {
                id: DocumentTabId::SchemaObject {
                    connection_id: item.connection_id,
                    schema: item.schema.clone(),
                    kind,
                    name: item.name.clone(),
                },
                title: item.name.clone(),
                connection_id: item.connection_id,
                execution_schema: item.schema.clone(),
                dirty: false,
                initial_sql: None,
            }
        } else {
            DocumentTab {
                id: DocumentTabId::TableData {
                    connection_id: item.connection_id,
                    schema: item.schema.clone(),
                    table: item.name.clone(),
                },
                title: item.name.clone(),
                connection_id: item.connection_id,
                execution_schema: item.schema.clone(),
                dirty: false,
                initial_sql: None,
            }
        };
        self.app_state.update(cx, |s, cx| {
            s.record_recent_object(obj_ref, cx);
            s.open_or_activate_tab(tab, cx);
        });
    }

    fn is_item_active(item: &CatalogObjectItem, active_tab_id: Option<&DocumentTabId>) -> bool {
        let Some(tab_id) = active_tab_id else {
            return false;
        };
        match tab_id {
            DocumentTabId::TableData {
                connection_id,
                schema,
                table,
            } => {
                *connection_id == item.connection_id
                    && *schema == item.schema
                    && table.eq_ignore_ascii_case(&item.name)
            }
            DocumentTabId::ObjectDetail {
                connection_id,
                schema,
                name,
                ..
            } => {
                *connection_id == item.connection_id
                    && *schema == item.schema
                    && name.eq_ignore_ascii_case(&item.name)
            }
            DocumentTabId::SchemaObject {
                connection_id,
                schema,
                name,
                ..
            } => {
                *connection_id == item.connection_id
                    && *schema == item.schema
                    && name.eq_ignore_ascii_case(&item.name)
            }
            _ => false,
        }
    }

    fn item_icon(item: &CatalogObjectItem) -> IconName {
        match item.kind {
            None => IconName::Table2,
            Some(SchemaObjectKind::View | SchemaObjectKind::MaterializedView) => IconName::Eye,
            Some(SchemaObjectKind::Sequence) => IconName::Hash,
            Some(SchemaObjectKind::Trigger) => IconName::Zap,
            Some(SchemaObjectKind::Procedure | SchemaObjectKind::Function) => IconName::Code,
        }
    }

    fn render_connections_dock(
        &self,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let (sorted_conns, active_conn_id, fav_ids) = {
            let s = self.app_state.read(cx);
            (
                s.sorted_connections().into_iter().cloned().collect::<Vec<_>>(),
                s.active_connection_id,
                s.favorite_connection_ids.clone(),
            )
        };
        let kw = self.conn_search_input.read(cx).value().trim().to_lowercase();
        let filtered: Vec<_> = sorted_conns
            .into_iter()
            .filter(|c| {
                kw.is_empty()
                    || c.name.to_lowercase().contains(&kw)
                    || c.db_type.label().to_lowercase().contains(&kw)
                    || c.jdbc_url.to_lowercase().contains(&kw)
            })
            .collect();

        let top_bar = div()
            .w_full()
            .h(px(32.0))
            .flex_shrink_0()
            .px(px(10.0))
            .border_b_1()
            .border_color(ThemeTokens::color(tokens.border_subtle))
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_size(px(FONT_XS))
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .text_color(ThemeTokens::color(tokens.text_secondary))
                    .child("CONNECTIONS"),
            )
            .child(
                Button::new("dock-conn-new")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Plus)
                    .tooltip("管理 / 新建连接")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.app_state.update(cx, |s, cx| {
                            s.open_management(ManagementSection::Connections, cx);
                        });
                    })),
            );

        let search_row = div()
            .w_full()
            .flex_shrink_0()
            .px(px(8.0))
            .py(px(6.0))
            .border_b_1()
            .border_color(ThemeTokens::color(tokens.border_subtle))
            .child(
                Input::new(&self.conn_search_input)
                    .xsmall()
                    .prefix(
                        Icon::new(IconName::Search)
                            .size(px(12.0))
                            .text_color(ThemeTokens::color(tokens.text_muted)),
                    )
                    .cleanable(true),
            );

        let total = filtered.len();
        let body = if filtered.is_empty() {
            div()
                .flex_1()
                .min_h_0()
                .child(PanelEmpty::render(
                    IconName::Database,
                    if kw.is_empty() {
                        "暂无数据库连接"
                    } else {
                        "无匹配连接"
                    },
                    Some("点击右上角 + 新建数据库连接".into()),
                    tokens,
                ))
                .into_any_element()
        } else {
            let mut list = div().flex().flex_col().py(px(4.0));
            let groups: [(&str, Vec<&zql_core::ConnectionProfile>); 4] = [
                (
                    "收藏",
                    filtered
                        .iter()
                        .filter(|c| fav_ids.contains(&c.id))
                        .collect(),
                ),
                (
                    "生产环境 · PROD",
                    filtered
                        .iter()
                        .filter(|c| !fav_ids.contains(&c.id) && c.environment == Environment::Prod)
                        .collect(),
                ),
                (
                    "测试环境 · TEST",
                    filtered
                        .iter()
                        .filter(|c| !fav_ids.contains(&c.id) && c.environment == Environment::Test)
                        .collect(),
                ),
                (
                    "开发环境 · DEV",
                    filtered
                        .iter()
                        .filter(|c| !fav_ids.contains(&c.id) && c.environment == Environment::Dev)
                        .collect(),
                ),
            ];
            let mut row_seq = 0usize;
            for (heading, group_items) in groups {
                if group_items.is_empty() {
                    continue;
                }
                list = list.child(
                    div()
                        .px(px(10.0))
                        .pt(px(6.0))
                        .pb(px(2.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_size(px(FONT_XS))
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .text_color(ThemeTokens::color(tokens.text_muted))
                        .child(heading)
                        .child(format!("{}", group_items.len())),
                );
                for conn in group_items {
                    let ix = row_seq;
                    row_seq += 1;
                    let cid = conn.id;
                    let is_active = active_conn_id == Some(cid);
                    let is_fav = fav_ids.contains(&cid);
                    let dot_hex = match conn.environment {
                        Environment::Prod => tokens.danger,
                        Environment::Test => tokens.warning,
                        Environment::Dev => tokens.success,
                    };
                    let hover_bg = if is_active {
                        ThemeTokens::color(tokens.surface_active)
                    } else {
                        ThemeTokens::color(tokens.surface_hover)
                    };
                    let subtitle = format!(
                        "{} · {}",
                        conn.db_type.label(),
                        conn.jdbc_url
                            .trim_start_matches("jdbc:")
                            .chars()
                            .take(36)
                            .collect::<String>()
                    );
                    let mut row = div()
                        .id(("dock-conn-row", ix))
                        .relative()
                        .py(px(4.0))
                        .px(px(10.0))
                        .bg(if is_active {
                            ThemeTokens::color(tokens.surface_active)
                        } else {
                            ThemeTokens::color_alpha(0x000000, 0.0)
                        })
                        .hover(move |s| s.bg(hover_bg))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.app_state
                                    .update(cx, |s, cx| s.select_connection(cid, cx));
                            }),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(1.0))
                                .min_w_0()
                                .flex_1()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .min_w_0()
                                        .child(status_dot(dot_hex))
                                        .child(matched_text(
                                            &conn.name,
                                            &kw,
                                            if is_active {
                                                tokens.text
                                            } else {
                                                tokens.text_secondary
                                            },
                                            tokens,
                                            FONT_SM,
                                            is_active,
                                        )),
                                )
                                .child(
                                    div()
                                        .pl(px(12.0))
                                        .truncate()
                                        .text_size(px(FONT_XS))
                                        .text_color(ThemeTokens::color(tokens.text_muted))
                                        .child(subtitle),
                                ),
                        );
                    if is_active {
                        row = row.child(
                            div()
                                .absolute()
                                .left_0()
                                .top(px(3.0))
                                .bottom(px(3.0))
                                .w(px(2.0))
                                .bg(ThemeTokens::color(if conn.environment == Environment::Prod {
                                    tokens.danger
                                } else {
                                    tokens.primary
                                })),
                        );
                    }

                    let mut trailing = div().flex().items_center().gap(px(4.0)).flex_shrink_0();
                    if conn.environment == Environment::Prod
                        || conn.environment == Environment::Test
                    {
                        trailing = trailing.child(env_badge(conn.environment, tokens));
                    }
                    if conn.readonly {
                        trailing = trailing.child(readonly_badge(tokens));
                    }
                    if is_fav {
                        trailing = trailing.child(
                            Icon::new(IconName::Star)
                                .size(px(11.0))
                                .text_color(ThemeTokens::color(tokens.warning)),
                        );
                    }
                    row = row.child(trailing);
                    list = list.child(row);
                }
            }
            div()
                .id("dock-conns-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .child(list)
                .into_any_element()
        };

        let footer = div()
            .w_full()
            .h(px(24.0))
            .flex_shrink_0()
            .px(px(10.0))
            .border_t_1()
            .border_color(ThemeTokens::color(tokens.border_subtle))
            .flex()
            .items_center()
            .justify_between()
            .text_size(px(FONT_XS))
            .text_color(ThemeTokens::color(tokens.text_muted))
            .child(format!("{total} 个连接"))
            .child("单击切换");

        div()
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .bg(ThemeTokens::color(tokens.surface_subtle))
            .flex()
            .flex_col()
            .child(top_bar)
            .child(search_row)
            .child(body)
            .child(footer)
            .into_any_element()
    }
}

impl Render for ResourceExplorerView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (
            tokens,
            collapsed,
            dock_mode,
            active_conn_id,
            explorer_schema,
            catalog,
            fav_objects,
            recent_objects,
            active_tab_id,
        ) = {
            let state = self.app_state.read(cx);
            (
                state.tokens(),
                state.explorer_collapsed,
                state.left_dock_mode,
                state.active_connection_id,
                state.explorer_schema.clone(),
                state.active_catalog().cloned(),
                state.favorite_objects.clone(),
                state.recent_objects.clone(),
                state.active_tab_id.clone(),
            )
        };

        if collapsed {
            return div().w(px(0.0)).overflow_hidden().into_any_element();
        }

        if dock_mode == LeftDockMode::Connections {
            return self.render_connections_dock(&tokens, cx);
        }

        let keyword = self.search_input.read(cx).value().trim().to_lowercase();
        let cat_ref = catalog.as_ref();
        let schemas = cat_ref.map(|c| c.schemas.clone()).unwrap_or_default();

        // Compact 32px header bar: Schema selector on left + Refresh / Create / More icons on right
        let state_for_schema = self.app_state.clone();
        let state_for_more = self.app_state.clone();
        let schema_for_more = explorer_schema.clone();
        let schema_label = explorer_schema
            .clone()
            .unwrap_or_else(|| "默认 Schema".to_string());

        let header_left: gpui_kit::AnyElement = if active_conn_id.is_some() {
            Button::new("explorer-schema-select")
                .ghost()
                .xsmall()
                .dropdown_caret(true)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .min_w_0()
                        .max_w(px(140.0))
                        .child(
                            Icon::new(IconName::Database)
                                .size(px(12.0))
                                .flex_shrink_0()
                                .text_color(ThemeTokens::color(tokens.text_secondary)),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(FONT_SM))
                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                                .text_color(ThemeTokens::color(tokens.text))
                                .child(schema_label),
                        ),
                )
                .dropdown_menu(move |mut menu: PopupMenu, _window, _cx| {
                    menu = menu.min_w(px(200.0)).max_h(px(300.0)).scrollable(true);
                    if schemas.is_empty() {
                        menu = menu.item(PopupMenuItem::new("暂无可用 Schema").disabled(true));
                    } else {
                        for sc in &schemas {
                            let sc_val = sc.clone();
                            let st = state_for_schema.clone();
                            menu = menu.item(PopupMenuItem::new(sc.clone()).on_click(
                                move |_, _, cx| {
                                    st.update(cx, |s, cx| {
                                        s.set_explorer_schema(Some(sc_val.clone()), cx);
                                    });
                                },
                            ));
                        }
                    }
                    menu
                })
                .into_any_element()
        } else {
            div()
                .text_size(px(FONT_XS))
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .text_color(ThemeTokens::color(tokens.text_secondary))
                .child("EXPLORER")
                .into_any_element()
        };

        let explorer_header = div()
            .w_full()
            .h(px(32.0))
            .flex_shrink_0()
            .pl(px(8.0))
            .pr(px(6.0))
            .border_b_1()
            .border_color(ThemeTokens::color(tokens.border_subtle))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(4.0))
            .child(div().min_w_0().flex_1().overflow_hidden().child(header_left))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(1.0))
                    .flex_shrink_0()
                    .child(
                        Button::new("explorer-create-table")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Plus)
                            .tooltip("新建表")
                            .on_click(cx.listener({
                                let schema = explorer_schema.clone();
                                move |this, _, _, cx| {
                                    if let Some(cid) = active_conn_id {
                                        let sc = schema.clone();
                                        this.app_state.update(cx, |_, cx| {
                                            cx.emit(WorkbenchEvent::OpenCreateTable {
                                                connection_id: cid,
                                                schema: sc,
                                            });
                                        });
                                    } else {
                                        this.app_state.update(cx, |s, cx| {
                                            s.open_management(ManagementSection::Connections, cx);
                                        });
                                    }
                                }
                            })),
                    )
                    .child(
                        Button::new("explorer-refresh")
                            .ghost()
                            .xsmall()
                            .icon(IconName::RefreshCw)
                            .tooltip("刷新元数据")
                            .on_click(cx.listener({
                                let schema = explorer_schema.clone();
                                move |this, _, _, cx| {
                                    if let Some(cid) = active_conn_id {
                                        let sc = schema.clone();
                                        this.app_state.update(cx, |_, cx| {
                                            cx.emit(WorkbenchEvent::MetadataInvalidated {
                                                connection_id: cid,
                                                schema: sc,
                                            });
                                        });
                                    }
                                }
                            })),
                    )
                    .child(
                        Button::new("explorer-more-menu")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Ellipsis)
                            .tooltip("更多资源操作")
                            .dropdown_menu(move |menu: PopupMenu, _, _| {
                                let st1 = state_for_more.clone();
                                let st2 = state_for_more.clone();
                                let st3 = state_for_more.clone();
                                let sc1 = schema_for_more.clone();
                                let sc2 = schema_for_more.clone();
                                let sc3 = schema_for_more.clone();
                                menu.min_w(px(200.0))
                                    .item(
                                        PopupMenuItem::new("ER 关系图")
                                            .icon(IconName::Sparkles)
                                            .disabled(active_conn_id.is_none())
                                            .on_click(move |_, _, cx| {
                                                if let Some(cid) = active_conn_id {
                                                    let tab = DocumentTab {
                                                        id: DocumentTabId::ErDiagram {
                                                            connection_id: cid,
                                                            schema: sc1.clone(),
                                                        },
                                                        title: format!(
                                                            "ER 图 ({})",
                                                            sc1.as_deref().unwrap_or("默认")
                                                        ),
                                                        connection_id: cid,
                                                        execution_schema: sc1.clone(),
                                                        dirty: false,
                                                        initial_sql: None,
                                                    };
                                                    st1.update(cx, |s, cx| {
                                                        s.open_or_activate_tab(tab, cx);
                                                    });
                                                }
                                            }),
                                    )
                                    .item(
                                        PopupMenuItem::new("新建表…")
                                            .icon(IconName::Plus)
                                            .disabled(active_conn_id.is_none())
                                            .on_click(move |_, _, cx| {
                                                if let Some(cid) = active_conn_id {
                                                    let sc = sc2.clone();
                                                    st2.update(cx, |_, cx| {
                                                        cx.emit(WorkbenchEvent::OpenCreateTable {
                                                            connection_id: cid,
                                                            schema: sc,
                                                        });
                                                    });
                                                }
                                            }),
                                    )
                                    .item(
                                        PopupMenuItem::new("全库数据检索")
                                            .icon(IconName::Search)
                                            .disabled(active_conn_id.is_none())
                                            .on_click(move |_, _, cx| {
                                                if let Some(cid) = active_conn_id {
                                                    let sc = sc3.clone();
                                                    st3.update(cx, |_, cx| {
                                                        cx.emit(WorkbenchEvent::OpenDataSearch {
                                                            connection_id: cid,
                                                            schema: sc,
                                                            table: None,
                                                        });
                                                    });
                                                }
                                            }),
                                    )
                            }),
                    ),
            );

        if active_conn_id.is_none() {
            let hover_bg = ThemeTokens::color(tokens.surface_hover);
            return div()
                .size_full()
                .min_w_0()
                .overflow_hidden()
                .bg(ThemeTokens::color(tokens.surface_subtle))
                .flex()
                .flex_col()
                .child(explorer_header)
                .child(
                    div().flex_1().min_w_0().overflow_hidden().p(px(10.0)).child(
                        div()
                            .id("explorer-empty-conn-cta")
                            .w_full()
                            .min_w_0()
                            .overflow_hidden()
                            .px(px(10.0))
                            .py(px(10.0))
                            .rounded(ThemeTokens::radius_md())
                            .bg(ThemeTokens::color(tokens.surface))
                            .border_1()
                            .border_color(ThemeTokens::color(tokens.border))
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(6.0))
                            .text_size(px(FONT_SM))
                            .text_color(ThemeTokens::color(tokens.text_secondary))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.app_state.update(cx, |s, cx| {
                                        s.open_management(ManagementSection::Connections, cx);
                                    });
                                }),
                            )
                            .child(
                                Icon::new(IconName::Plus)
                                    .size(px(13.0))
                                    .flex_shrink_0()
                                    .text_color(ThemeTokens::color(tokens.primary)),
                            )
                            .child(div().truncate().child("连接数据库")),
                    ),
                )
                .into_any_element();
        }

        let cid = active_conn_id.unwrap_or_default();
        let fav_count = fav_objects.iter().filter(|o| o.connection_id == cid).count();
        let recent_count = recent_objects
            .iter()
            .filter(|o| o.connection_id == cid)
            .count();

        // Compact single search input + micro filter tabs (`全部` / `★` / `最近`)
        let tab_pill = |id: &'static str,
                        label: String,
                        tab: ExplorerFilterTab,
                        active: bool,
                        tokens: &ThemeTokens,
                        cx: &mut Context<Self>| {
            let hover_bg = ThemeTokens::color(tokens.surface_hover);
            div()
                .id(SharedString::from(id))
                .px(px(6.0))
                .py(px(2.0))
                .rounded(ThemeTokens::radius_xs())
                .bg(if active {
                    ThemeTokens::color(tokens.surface_active)
                } else {
                    ThemeTokens::color_alpha(0x000000, 0.0)
                })
                .text_size(px(FONT_XS))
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
                .cursor_pointer()
                .hover(move |s| if active { s } else { s.bg(hover_bg) })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.filter_tab = tab;
                        cx.notify();
                    }),
                )
                .child(label)
        };

        let filter_bar = div()
            .w_full()
            .flex_shrink_0()
            .px(px(8.0))
            .py(px(6.0))
            .border_b_1()
            .border_color(ThemeTokens::color(tokens.border_subtle))
            .flex()
            .flex_col()
            .gap(px(5.0))
            .child(
                Input::new(&self.search_input)
                    .xsmall()
                    .prefix(
                        Icon::new(IconName::Search)
                            .size(px(12.0))
                            .text_color(ThemeTokens::color(tokens.text_muted)),
                    )
                    .cleanable(true),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(3.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(3.0))
                            .child(tab_pill(
                                "exp-tab-all",
                                "对象树".to_string(),
                                ExplorerFilterTab::All,
                                self.filter_tab == ExplorerFilterTab::All,
                                &tokens,
                                cx,
                            ))
                            .child(tab_pill(
                                "exp-tab-fav",
                                if fav_count > 0 {
                                    format!("收藏 {fav_count}")
                                } else {
                                    "收藏".to_string()
                                },
                                ExplorerFilterTab::Favorites,
                                self.filter_tab == ExplorerFilterTab::Favorites,
                                &tokens,
                                cx,
                            ))
                            .child(tab_pill(
                                "exp-tab-recent",
                                if recent_count > 0 {
                                    format!("最近 {recent_count}")
                                } else {
                                    "最近".to_string()
                                },
                                ExplorerFilterTab::Recent,
                                self.filter_tab == ExplorerFilterTab::Recent,
                                &tokens,
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(1.0))
                            .flex_shrink_0()
                            .child(
                                Button::new("exp-toggle-expand-all")
                                    .ghost()
                                    .xsmall()
                                    .compact()
                                    .icon(if self.expanded_kinds.is_empty() {
                                        IconName::ChevronsUpDown
                                    } else {
                                        IconName::ChevronsDownUp
                                    })
                                    .tooltip(if self.expanded_kinds.is_empty() {
                                        "展开全部分组"
                                    } else {
                                        "折叠全部分组"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if this.expanded_kinds.is_empty() {
                                            this.expand_all_groups(cx);
                                        } else {
                                            this.collapse_all_groups(cx);
                                        }
                                    })),
                            ),
                    ),
            );

        let total_tables = cat_ref.map_or(0, |c| c.tables.len());
        let total_views = cat_ref.map_or(0, |c| c.views.len() + c.materialized_views.len());
        let loaded_total = cat_ref.map_or(0, SchemaCatalog::loaded_count);
        let server_total = cat_ref.map_or(0, |c| c.total_count);
        let has_more = cat_ref.is_some_and(|c| c.has_more);

        let tree_body: gpui_kit::AnyElement = if cat_ref.is_some_and(|c| c.loading) {
            div()
                .flex_1()
                .min_h_0()
                .child(PanelLoading::render("加载元数据...", &tokens))
                .into_any_element()
        } else if let Some(err) = cat_ref.and_then(|c| c.error.clone()) {
            let sc_retry = explorer_schema.clone();
            div()
                .flex_1()
                .min_h_0()
                .p(px(8.0))
                .child(ErrorBanner::render(
                    "explorer-retry-load",
                    err,
                    Some(cx.listener(move |this, _, _, cx| {
                        let sc = sc_retry.clone();
                        this.app_state.update(cx, |_, cx| {
                            cx.emit(WorkbenchEvent::MetadataInvalidated {
                                connection_id: cid,
                                schema: sc,
                            });
                        });
                    })),
                    &tokens,
                ))
                .into_any_element()
        } else {
            match self.filter_tab {
                ExplorerFilterTab::Favorites => {
                    let items: Vec<CatalogObjectItem> = fav_objects
                        .iter()
                        .filter(|o| {
                            o.connection_id == cid
                                && (keyword.is_empty()
                                    || o.object_name.to_lowercase().contains(&keyword))
                        })
                        .map(|o| CatalogObjectItem {
                            connection_id: o.connection_id,
                            schema: o.schema_name.clone(),
                            name: o.object_name.clone(),
                            object_type: o.object_type.clone(),
                            kind: object_type_to_kind(&o.object_type),
                            comment: None,
                        })
                        .collect();
                    if items.is_empty() {
                        div()
                            .flex_1()
                            .min_h_0()
                            .child(PanelEmpty::render(IconName::Star, "暂无收藏对象", None, &tokens))
                            .into_any_element()
                    } else {
                        self.render_flat_list(&items, active_tab_id.as_ref(), &tokens, cx)
                            .into_any_element()
                    }
                }
                ExplorerFilterTab::Recent => {
                    let items: Vec<CatalogObjectItem> = recent_objects
                        .iter()
                        .filter(|o| {
                            o.connection_id == cid
                                && (keyword.is_empty()
                                    || o.object_name.to_lowercase().contains(&keyword))
                        })
                        .map(|o| CatalogObjectItem {
                            connection_id: o.connection_id,
                            schema: o.schema_name.clone(),
                            name: o.object_name.clone(),
                            object_type: o.object_type.clone(),
                            kind: object_type_to_kind(&o.object_type),
                            comment: None,
                        })
                        .collect();
                    if items.is_empty() {
                        div()
                            .flex_1()
                            .min_h_0()
                            .child(PanelEmpty::render(
                                IconName::Clock,
                                "暂无最近访问",
                                None,
                                &tokens,
                            ))
                            .into_any_element()
                    } else {
                        self.render_flat_list(&items, active_tab_id.as_ref(), &tokens, cx)
                            .into_any_element()
                    }
                }
                ExplorerFilterTab::All => {
                    let cat = catalog.unwrap_or_default();
                    self.render_collapsible_tree(
                        cid,
                        explorer_schema.clone(),
                        &cat,
                        &keyword,
                        active_tab_id.as_ref(),
                        &tokens,
                        cx,
                    )
                    .into_any_element()
                }
            }
        };

        let footer_summary = if has_more && server_total > loaded_total {
            format!("已加载 {loaded_total} / {server_total}")
        } else if total_views > 0 {
            format!("{total_tables} 表 · {total_views} 视图")
        } else {
            format!("{total_tables} 表")
        };

        let footer = div()
            .w_full()
            .h(px(24.0))
            .flex_shrink_0()
            .px(px(10.0))
            .border_t_1()
            .border_color(ThemeTokens::color(tokens.border_subtle))
            .flex()
            .items_center()
            .justify_between()
            .text_size(px(FONT_XS))
            .text_color(ThemeTokens::color(tokens.text_muted))
            .child(footer_summary)
            .child(
                div()
                    .max_w(px(110.0))
                    .truncate()
                    .child(explorer_schema.as_deref().unwrap_or("default").to_string()),
            );

        div()
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .bg(ThemeTokens::color(tokens.surface_subtle))
            .flex()
            .flex_col()
            .child(explorer_header)
            .child(filter_bar)
            .child(tree_body)
            .child(footer)
            .into_any_element()
    }
}

impl ResourceExplorerView {
    #[allow(clippy::too_many_arguments)]
    fn render_collapsible_tree(
        &self,
        connection_id: i64,
        explorer_schema: Option<String>,
        cat: &SchemaCatalog,
        keyword: &str,
        active_tab_id: Option<&DocumentTabId>,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let searching = !keyword.is_empty();
        let mut tree = div().flex().flex_col().py(px(4.0));
        let mut any_rendered = false;
        let mut row_seq = 0usize;

        for kind in ExplorerObjectKind::ALL {
            let all_items = kind.items(cat);
            let matched: Vec<&CatalogObjectItem> = all_items
                .iter()
                .filter(|i| {
                    !searching
                        || i.name.to_lowercase().contains(keyword)
                        || i.comment
                            .as_deref()
                            .is_some_and(|c| c.to_lowercase().contains(keyword))
                })
                .collect();

            // Always show TABLES group when not searching; hide empty non-table groups to keep tree ultra-clean
            if matched.is_empty() && (searching || kind != ExplorerObjectKind::Tables) {
                continue;
            }
            any_rendered = true;
            let expanded = searching || self.expanded_kinds.contains(&kind);
            let hover_bg = ThemeTokens::color(tokens.surface_hover);

            let group_header = div()
                .id(SharedString::from(format!("tree-grp-{kind:?}")))
                .h(px(24.0))
                .px(px(8.0))
                .flex()
                .items_center()
                .justify_between()
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.toggle_kind_group(kind, cx);
                    }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            Icon::new(if expanded {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .size(px(12.0))
                            .text_color(ThemeTokens::color(tokens.text_muted)),
                        )
                        .child(
                            div()
                                .text_size(px(FONT_XS))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(ThemeTokens::color(tokens.text_secondary))
                                .child(kind.group_heading()),
                        ),
                )
                .child(
                    div()
                        .text_size(px(FONT_XS))
                        .text_color(ThemeTokens::color(tokens.text_muted))
                        .child(format!("{}", matched.len())),
                );

            tree = tree.child(group_header);

            if expanded {
                if matched.is_empty() {
                    tree = tree.child(
                        div()
                            .pl(px(24.0))
                            .py(px(4.0))
                            .text_size(px(FONT_XS))
                            .text_color(ThemeTokens::color(tokens.text_muted))
                            .child("暂无对象"),
                    );
                } else {
                    let mut group_rows = div()
                        .ml(px(13.0))
                        .border_l_1()
                        .border_color(ThemeTokens::color(tokens.border_subtle))
                        .flex()
                        .flex_col();
                    for item in matched {
                        group_rows = group_rows.child(self.render_object_row(
                            row_seq,
                            item,
                            active_tab_id,
                            tokens,
                            true,
                            cx,
                        ));
                        row_seq += 1;
                    }
                    tree = tree.child(group_rows);
                }
            }
        }

        if searching && (cat.has_more || !cat.loaded_keyword.eq_ignore_ascii_case(keyword)) {
            let sc_search = explorer_schema.clone();
            let kw_search = keyword.to_string();
            tree = tree.child(
                div()
                    .px(px(8.0))
                    .py(px(6.0))
                    .child(
                        Button::new("explorer-server-search")
                            .ghost()
                            .xsmall()
                            .w_full()
                            .icon(IconName::Search)
                            .label(format!("在服务端检索「{keyword}」"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.app_state.update(cx, |_, cx| {
                                    cx.emit(WorkbenchEvent::LoadMoreExplorerObjects {
                                        connection_id,
                                        schema: sc_search.clone(),
                                        keyword: kw_search.clone(),
                                        page: 0,
                                    });
                                });
                            })),
                    ),
            );
        }

        if cat.has_more {
            let loaded = cat.loaded_count();
            let remaining = cat.total_count.saturating_sub(loaded);
            let next_page = cat.page + 1;
            let loaded_kw = cat.loaded_keyword.clone();
            let sc_more = explorer_schema.clone();
            let label = if cat.loading_more {
                "正在加载更多对象...".to_string()
            } else if remaining > 0 {
                format!("加载更多（剩余 {remaining} 个）")
            } else {
                "加载更多".to_string()
            };
            tree = tree.child(
                div()
                    .px(px(8.0))
                    .py(px(6.0))
                    .child(
                        Button::new("explorer-load-more")
                            .secondary()
                            .xsmall()
                            .w_full()
                            .icon(IconName::ChevronDown)
                            .label(label)
                            .loading(cat.loading_more)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.app_state.update(cx, |s, cx| {
                                    if let Some(c) = s.catalogs.get_mut(&connection_id) {
                                        c.loading_more = true;
                                    }
                                    cx.emit(WorkbenchEvent::LoadMoreExplorerObjects {
                                        connection_id,
                                        schema: sc_more.clone(),
                                        keyword: loaded_kw.clone(),
                                        page: next_page,
                                    });
                                    cx.notify();
                                });
                            })),
                    ),
            );
        }

        if !any_rendered && !cat.has_more {
            return div()
                .flex_1()
                .min_h_0()
                .child(PanelEmpty::render(
                    IconName::Search,
                    if searching {
                        "未找到匹配对象"
                    } else {
                        "当前 Schema 暂无对象"
                    },
                    None,
                    tokens,
                ))
                .into_any_element();
        }

        div()
            .id("explorer-tree-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(tree)
            .into_any_element()
    }

    fn render_flat_list(
        &self,
        items: &[CatalogObjectItem],
        active_tab_id: Option<&DocumentTabId>,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut col = div().flex().flex_col().py(px(4.0));
        for (ix, item) in items.iter().enumerate() {
            col = col.child(self.render_object_row(ix, item, active_tab_id, tokens, false, cx));
        }
        div()
            .id("explorer-flat-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(col)
    }

    fn render_object_row(
        &self,
        ix: usize,
        item: &CatalogObjectItem,
        active_tab_id: Option<&DocumentTabId>,
        tokens: &ThemeTokens,
        indented: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let is_active = Self::is_item_active(item, active_tab_id);
        let is_table = item.kind.is_none();
        let search_kw = self.search_input.read(cx).value().trim().to_string();
        let (is_fav, col_entry_opt) = {
            let st = self.app_state.read(cx);
            let fav = st.is_favorite_object(
                item.connection_id,
                item.schema.as_deref(),
                &item.name,
            );
            let key = TableColumnCacheKey::new(item.connection_id, item.schema.clone(), &item.name);
            let cols = if is_table && self.expanded_tables.contains(&key) {
                Some(
                    st.explorer_table_columns
                        .get(&key)
                        .cloned()
                        .unwrap_or_default(),
                )
            } else {
                None
            };
            (fav, cols)
        };
        let is_expanded = col_entry_opt.is_some();

        let item_click = item.clone();
        let item_menu = item.clone();
        let item_struct_quick = item.clone();
        let item_sql_quick = item.clone();
        let item_fav_quick = item.clone();
        let app_state_menu = self.app_state.clone();
        let hover_bg = if is_active {
            ThemeTokens::color(tokens.surface_active)
        } else {
            ThemeTokens::color(tokens.surface_hover)
        };
        let row_bg = if is_active {
            ThemeTokens::color(tokens.surface_active)
        } else {
            ThemeTokens::color_alpha(0x000000, 0.0)
        };
        let icon_color = if is_active {
            tokens.primary
        } else if is_table {
            tokens.text_secondary
        } else {
            tokens.warning
        };
        let group_name = SharedString::from(format!("exp-row-g-{ix}"));

        let mut left_content = div()
            .flex()
            .items_center()
            .gap(px(5.0))
            .min_w_0()
            .flex_1();

        if is_table {
            let cid_exp = item.connection_id;
            let sc_exp = item.schema.clone();
            let tbl_exp = item.name.clone();
            let chev_hover = ThemeTokens::color(tokens.surface_active);
            left_content = left_content.child(
                div()
                    .id(("explorer-tbl-exp", ix))
                    .w(px(16.0))
                    .h(px(18.0))
                    .rounded(ThemeTokens::radius_xs())
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(move |s| s.bg(chev_hover))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle_table_columns(cid_exp, sc_exp.clone(), &tbl_exp, cx);
                        }),
                    )
                    .child(
                        Icon::new(if is_expanded {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        })
                        .size(px(11.0))
                        .text_color(ThemeTokens::color(tokens.text_muted)),
                    ),
            );
        }

        left_content = left_content
            .child(
                Icon::new(Self::item_icon(item))
                    .size(px(12.5))
                    .flex_shrink_0()
                    .text_color(ThemeTokens::color(icon_color)),
            )
            .child(matched_text(
                &item.name,
                &search_kw,
                if is_active {
                    tokens.text
                } else {
                    tokens.text_secondary
                },
                tokens,
                FONT_SM,
                is_active,
            ))
            .children(item.comment.as_ref().filter(|c| !c.is_empty()).map(|c| {
                div()
                    .text_size(px(FONT_XS))
                    .text_color(ThemeTokens::color(tokens.text_muted))
                    .truncate()
                    .child(c.clone())
            }));

        let mut row = div()
            .id(("explorer-obj-row", ix))
            .group(group_name.clone())
            .relative()
            .h(px(24.0))
            .pl(px(if indented { 4.0 } else { 8.0 }))
            .pr(px(6.0))
            .bg(row_bg)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(4.0))
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.open_item_primary(&item_click, cx);
                }),
            )
            .child(left_content);

        if is_active {
            row = row.child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(2.0))
                    .bottom(px(2.0))
                    .w(px(2.0))
                    .bg(ThemeTokens::color(tokens.primary)),
            );
        }

        // Winc/Zed-style hover-reveal row quick actions (always visible for active / starred)
        let mut quick = div()
            .flex()
            .items_center()
            .gap(px(1.0))
            .flex_shrink_0()
            .opacity(if is_active || is_fav { 1.0 } else { 0.0 })
            .group_hover(group_name, |s| s.opacity(1.0));

        if is_table {
            quick = quick
                .child(
                    Button::new(("explorer-row-struct", ix))
                        .ghost()
                        .xsmall()
                        .compact()
                        .icon(IconName::Layers)
                        .tooltip("打开表结构")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            let tab = DocumentTab {
                                id: DocumentTabId::ObjectDetail {
                                    connection_id: item_struct_quick.connection_id,
                                    schema: item_struct_quick.schema.clone(),
                                    name: item_struct_quick.name.clone(),
                                    object_type: item_struct_quick.object_type.clone(),
                                },
                                title: format!("{} · 结构", item_struct_quick.name),
                                connection_id: item_struct_quick.connection_id,
                                execution_schema: item_struct_quick.schema.clone(),
                                dirty: false,
                                initial_sql: None,
                            };
                            this.app_state
                                .update(cx, |s, cx| s.open_or_activate_tab(tab, cx));
                        })),
                )
                .child(
                    Button::new(("explorer-row-sql", ix))
                        .ghost()
                        .xsmall()
                        .compact()
                        .icon(IconName::FileCode)
                        .tooltip("新建查询 SELECT")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            let target = match item_sql_quick.schema.as_deref() {
                                Some(sc) if !sc.is_empty() => {
                                    format!("{sc}.{}", item_sql_quick.name)
                                }
                                _ => item_sql_quick.name.clone(),
                            };
                            let sql = format!("SELECT * FROM {target}\nLIMIT 100;\n");
                            this.app_state.update(cx, |s, cx| {
                                s.open_new_sql_tab(
                                    item_sql_quick.connection_id,
                                    item_sql_quick.schema.clone(),
                                    Some(format!("{} · 查询", item_sql_quick.name)),
                                    Some(sql),
                                    cx,
                                );
                            });
                        })),
                );
        }

        quick = quick.child(
            Button::new(("explorer-row-fav", ix))
                .ghost()
                .xsmall()
                .compact()
                .icon(IconName::Star)
                .text_color(ThemeTokens::color(if is_fav {
                    tokens.warning
                } else {
                    tokens.text_muted
                }))
                .tooltip(if is_fav { "取消收藏" } else { "加入收藏" })
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    let obj = ObjectRef {
                        connection_id: item_fav_quick.connection_id,
                        schema_name: item_fav_quick.schema.clone(),
                        object_name: item_fav_quick.name.clone(),
                        object_type: item_fav_quick.object_type.clone(),
                    };
                    this.app_state
                        .update(cx, |s, cx| s.toggle_favorite_object(obj, cx));
                })),
        );
        row = row.child(quick);

        let row_with_menu = row.context_menu(move |mut menu: PopupMenu, _window, _cx| {
            let caps = explorer_context_menu_capabilities(item_menu.kind);
            let it_data = item_menu.clone();
            let it_struct = item_menu.clone();
            let it_source = item_menu.clone();
            let it_ddl = item_menu.clone();
            let it_life = item_menu.clone();
            let it_copy = item_menu.clone();
            let it_er = item_menu.clone();
            let it_search = item_menu.clone();
            let it_fav = item_menu.clone();

            let st_data = app_state_menu.clone();
            let st_struct = app_state_menu.clone();
            let st_source = app_state_menu.clone();
            let st_ddl = app_state_menu.clone();
            let st_life = app_state_menu.clone();
            let st_er = app_state_menu.clone();
            let st_search = app_state_menu.clone();
            let st_fav = app_state_menu.clone();

            if caps.can_open_data {
                menu = menu.item(
                    PopupMenuItem::new("打开数据")
                        .icon(IconName::Table2)
                        .on_click(move |_, _, cx| {
                            let tab = DocumentTab {
                                id: DocumentTabId::TableData {
                                    connection_id: it_data.connection_id,
                                    schema: it_data.schema.clone(),
                                    table: it_data.name.clone(),
                                },
                                title: it_data.name.clone(),
                                connection_id: it_data.connection_id,
                                execution_schema: it_data.schema.clone(),
                                dirty: false,
                                initial_sql: None,
                            };
                            st_data.update(cx, |s, cx| s.open_or_activate_tab(tab, cx));
                        }),
                );
            }
            if caps.can_open_table_design {
                menu = menu.item(
                    PopupMenuItem::new("表结构 / 设计")
                        .icon(IconName::Layers)
                        .on_click(move |_, _, cx| {
                            let tab = DocumentTab {
                                id: DocumentTabId::ObjectDetail {
                                    connection_id: it_struct.connection_id,
                                    schema: it_struct.schema.clone(),
                                    name: it_struct.name.clone(),
                                    object_type: it_struct.object_type.clone(),
                                },
                                title: format!("{} · 结构", it_struct.name),
                                connection_id: it_struct.connection_id,
                                execution_schema: it_struct.schema.clone(),
                                dirty: false,
                                initial_sql: None,
                            };
                            st_struct.update(cx, |s, cx| s.open_or_activate_tab(tab, cx));
                        }),
                );
            }
            if caps.can_open_source
                && let Some(kind) = it_source.kind
            {
                menu = menu.item(
                    PopupMenuItem::new("查看定义 / 源码")
                        .icon(IconName::FileCode)
                        .on_click(move |_, _, cx| {
                            let tab = DocumentTab {
                                id: DocumentTabId::SchemaObject {
                                    connection_id: it_source.connection_id,
                                    schema: it_source.schema.clone(),
                                    kind,
                                    name: it_source.name.clone(),
                                },
                                title: it_source.name.clone(),
                                connection_id: it_source.connection_id,
                                execution_schema: it_source.schema.clone(),
                                dirty: false,
                                initial_sql: None,
                            };
                            st_source.update(cx, |s, cx| s.open_or_activate_tab(tab, cx));
                        }),
                );
            }
            menu = menu.item(
                PopupMenuItem::new("生成 DDL")
                    .icon(IconName::FileCode)
                    .on_click(move |_, _, cx| {
                        st_ddl.update(cx, |_, cx| {
                            cx.emit(WorkbenchEvent::GenerateDdl {
                                connection_id: it_ddl.connection_id,
                                schema: it_ddl.schema.clone(),
                                object_name: it_ddl.name.clone(),
                                object_type: it_ddl.object_type.clone(),
                            });
                        });
                    }),
            );
            if caps.can_manage_table {
                menu = menu.item(
                    PopupMenuItem::new("表管理")
                        .icon(IconName::Settings)
                        .on_click(move |_, _, cx| {
                            st_life.update(cx, |_, cx| {
                                cx.emit(WorkbenchEvent::OpenTableLifecycle {
                                    connection_id: it_life.connection_id,
                                    schema: it_life.schema.clone(),
                                    table: it_life.name.clone(),
                                });
                            });
                        }),
                );
            }
            menu = menu.separator().item(
                PopupMenuItem::new("复制名称")
                    .icon(IconName::Copy)
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(it_copy.name.clone()));
                    }),
            );
            if caps.can_open_er_diagram {
                menu = menu.item(
                    PopupMenuItem::new("ER 关系图")
                        .icon(IconName::Sparkles)
                        .on_click(move |_, _, cx| {
                            let tab = DocumentTab {
                                id: DocumentTabId::ErDiagram {
                                    connection_id: it_er.connection_id,
                                    schema: it_er.schema.clone(),
                                },
                                title: format!(
                                    "ER 图 ({})",
                                    it_er.schema.as_deref().unwrap_or("默认")
                                ),
                                connection_id: it_er.connection_id,
                                execution_schema: it_er.schema.clone(),
                                dirty: false,
                                initial_sql: None,
                            };
                            st_er.update(cx, |s, cx| s.open_or_activate_tab(tab, cx));
                        }),
                );
            }
            if caps.can_search_data {
                menu = menu.item(
                    PopupMenuItem::new("数据检索")
                        .icon(IconName::Search)
                        .on_click(move |_, _, cx| {
                            st_search.update(cx, |_, cx| {
                                cx.emit(WorkbenchEvent::OpenDataSearch {
                                    connection_id: it_search.connection_id,
                                    schema: it_search.schema.clone(),
                                    table: Some(it_search.name.clone()),
                                });
                            });
                        }),
                );
            }
            menu.separator().item(
                PopupMenuItem::new(if is_fav { "取消收藏" } else { "加入收藏" })
                    .icon(IconName::Star)
                    .on_click(move |_, _, cx| {
                        let obj = ObjectRef {
                            connection_id: it_fav.connection_id,
                            schema_name: it_fav.schema.clone(),
                            object_name: it_fav.name.clone(),
                            object_type: it_fav.object_type.clone(),
                        };
                        st_fav.update(cx, |s, cx| s.toggle_favorite_object(obj, cx));
                    }),
            )
        });

        let Some(col_entry) = col_entry_opt else {
            return div().child(row_with_menu);
        };

        // Expanded lightweight table columns sub-tree (click column to insert into active SQL)
        let mut cols_box = div()
            .ml(px(if indented { 20.0 } else { 24.0 }))
            .border_l_1()
            .border_color(ThemeTokens::color(tokens.border_subtle))
            .flex()
            .flex_col()
            .py(px(2.0));

        if col_entry.loading {
            cols_box = cols_box.child(
                div()
                    .h(px(22.0))
                    .pl(px(10.0))
                    .flex()
                    .items_center()
                    .text_size(px(FONT_XS))
                    .text_color(ThemeTokens::color(tokens.text_muted))
                    .child("正在加载字段…"),
            );
        } else if let Some(err) = col_entry.error {
            cols_box = cols_box.child(
                div()
                    .pl(px(10.0))
                    .pr(px(6.0))
                    .py(px(3.0))
                    .text_size(px(FONT_XS))
                    .text_color(ThemeTokens::color(tokens.danger))
                    .truncate()
                    .child(format!("加载失败: {err}")),
            );
        } else if col_entry.columns.is_empty() {
            cols_box = cols_box.child(
                div()
                    .h(px(22.0))
                    .pl(px(10.0))
                    .flex()
                    .items_center()
                    .text_size(px(FONT_XS))
                    .text_color(ThemeTokens::color(tokens.text_muted))
                    .child("无字段元数据"),
            );
        } else {
            let tbl_for_cols = item.name.clone();
            for (c_ix, col) in col_entry.columns.into_iter().enumerate() {
                let col_insert = col.name.clone();
                let col_copy = col.name.clone();
                let qual_copy = format!("{tbl_for_cols}.{}", col.name);
                let col_hover = ThemeTokens::color(tokens.surface_hover);
                let mut col_row = div()
                    .id(SharedString::from(format!("exp-col-{ix}-{c_ix}")))
                    .h(px(22.0))
                    .pl(px(8.0))
                    .pr(px(8.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(col_hover))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            let name = col_insert.clone();
                            this.app_state.update(cx, |_, cx| {
                                cx.emit(WorkbenchEvent::InsertTextIntoActiveSql(name));
                            });
                        }),
                    );

                let mut col_left = div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .min_w_0()
                    .flex_1();
                if col.primary_key {
                    col_left = col_left.child(key_badge("PK", tokens));
                } else if col.foreign_key {
                    col_left = col_left.child(key_badge("FK", tokens));
                } else {
                    col_left = col_left.child(
                        div()
                            .w(px(5.0))
                            .h(px(5.0))
                            .ml(px(3.0))
                            .mr(px(2.0))
                            .rounded(px(99.0))
                            .bg(ThemeTokens::color(if col.nullable {
                                tokens.border_strong
                            } else {
                                tokens.text_muted
                            }))
                            .flex_shrink_0(),
                    );
                }
                col_left = col_left.child(
                    div()
                        .truncate()
                        .text_size(px(FONT_XS))
                        .text_color(ThemeTokens::color(if col.primary_key {
                            tokens.text
                        } else {
                            tokens.text_secondary
                        }))
                        .child(col.name),
                );
                col_row = col_row.child(col_left).child(
                    div()
                        .max_w(px(88.0))
                        .truncate()
                        .flex_shrink_0()
                        .text_size(px(FONT_XS))
                        .text_color(ThemeTokens::color(tokens.text_muted))
                        .child(col.type_name),
                );
                let st_col_menu = self.app_state.clone();
                let col_insert_menu = col_copy.clone();
                cols_box = cols_box.child(col_row.context_menu(move |menu: PopupMenu, _, _| {
                    let c1 = col_copy.clone();
                    let c2 = qual_copy.clone();
                    let c3 = col_insert_menu.clone();
                    let st = st_col_menu.clone();
                    menu.min_w(px(180.0))
                        .item(
                            PopupMenuItem::new("插入字段名到 SQL")
                                .icon(IconName::FileCode)
                                .on_click(move |_, _, cx| {
                                    let txt = c3.clone();
                                    st.update(cx, |_, cx| {
                                        cx.emit(WorkbenchEvent::InsertTextIntoActiveSql(txt));
                                    });
                                }),
                        )
                        .item(
                            PopupMenuItem::new("复制字段名")
                                .icon(IconName::Copy)
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(c1.clone()));
                                }),
                        )
                        .item(
                            PopupMenuItem::new("复制限定名 (表.字段)")
                                .icon(IconName::Copy)
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(c2.clone()));
                                }),
                        )
                }));
            }
        }

        div().flex().flex_col().child(row_with_menu).child(cols_box)
    }
}

/// Capabilities shown in the Resource Explorer context menu for each object kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExplorerContextMenuCapabilities {
    pub can_open_data: bool,
    pub can_open_table_design: bool,
    pub can_open_source: bool,
    pub can_manage_table: bool,
    pub can_open_er_diagram: bool,
    pub can_search_data: bool,
}

pub fn explorer_context_menu_capabilities(
    kind: Option<SchemaObjectKind>,
) -> ExplorerContextMenuCapabilities {
    match kind {
        None => ExplorerContextMenuCapabilities {
            can_open_data: true,
            can_open_table_design: true,
            can_open_source: false,
            can_manage_table: true,
            can_open_er_diagram: true,
            can_search_data: true,
        },
        Some(SchemaObjectKind::View | SchemaObjectKind::MaterializedView) => {
            ExplorerContextMenuCapabilities {
                can_open_data: true,
                can_open_table_design: false,
                can_open_source: true,
                can_manage_table: false,
                can_open_er_diagram: false,
                can_search_data: true,
            }
        }
        Some(
            SchemaObjectKind::Function
            | SchemaObjectKind::Procedure
            | SchemaObjectKind::Trigger
            | SchemaObjectKind::Sequence,
        ) => ExplorerContextMenuCapabilities {
            can_open_data: false,
            can_open_table_design: false,
            can_open_source: true,
            can_manage_table: false,
            can_open_er_diagram: false,
            can_search_data: false,
        },
    }
}

fn object_type_to_kind(object_type: &str) -> Option<SchemaObjectKind> {
    match object_type.to_ascii_uppercase().as_str() {
        "VIEW" => Some(SchemaObjectKind::View),
        "MATERIALIZED VIEW" | "MATERIALIZED_VIEW" => Some(SchemaObjectKind::MaterializedView),
        "SEQUENCE" => Some(SchemaObjectKind::Sequence),
        "TRIGGER" => Some(SchemaObjectKind::Trigger),
        "PROCEDURE" => Some(SchemaObjectKind::Procedure),
        "FUNCTION" => Some(SchemaObjectKind::Function),
        _ => None,
    }
}
