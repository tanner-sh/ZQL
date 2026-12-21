use crate::{
    header::connection_switcher,
    primitives::{
        ErrorBanner, PanelEmpty, PanelLoading, env_badge, icon_button, key_badge, matched_text,
        readonly_badge, segmented_icon_item, segmented_trough, status_dot, window_drag_area,
    },
    state::{
        AppState, CatalogObjectItem, DocumentTab, DocumentTabId, LeftDockMode, SchemaCatalog,
        TableColumnCacheKey, WorkbenchEvent,
    },
    theme::{
        CONTROL_SM, FONT_MD, FONT_SM, ICON_SM, ICON_XS, ROW_LIST, ROW_MENU, ROW_TREE,
        SIDEBAR_CONN_ROW_HEIGHT, SIDEBAR_HEAD_HEIGHT, SPACE_2XL, SPACE_2XS, SPACE_LG, SPACE_MD, SPACE_SM,
        SPACE_XL, SPACE_XS, TRAFFIC_LIGHT_SAFE_WIDTH, ThemeTokens,
    },
};
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Icon, IconName as ComponentIconName, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputEvent, InputState},
        menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem},
        scroll::ScrollableElement as _,
        tooltip::Tooltip,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use std::{cell::Cell, collections::HashSet, rc::Rc};
use zql_core::{Environment, ManagementSection, SchemaObjectKind};
use zql_store::ObjectRef;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExplorerFilterTab {
    All,
    Favorites,
    Recent,
}

/// Sub-views of the sidebar "历史" segment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum HistoryTab {
    #[default]
    Queries,
    Recent,
    Favorites,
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

/// Winc floating sidebar panel content:
/// - Row 1: traffic-light safe area + sidebar toggle + segmented control (对象树 / 连接 / 历史), window drag region
/// - Row 2: connection monogram switcher + segment-specific actions
/// - Body: `LeftDockMode::Explorer` object tree (+ bottom "结构" section), `Connections` quick switcher,
///   `History` SQL history / recent objects / favorites
pub struct ResourceExplorerView {
    app_state: Entity<AppState>,
    search_input: Entity<InputState>,
    conn_search_input: Entity<InputState>,
    history_input: Entity<InputState>,
    expanded_kinds: HashSet<ExplorerObjectKind>,
    expanded_tables: HashSet<TableColumnCacheKey>,
    history_tab: HistoryTab,
    structure_open: bool,
    structure_requested: Option<TableColumnCacheKey>,
    drag_armed: Rc<Cell<bool>>,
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
                .placeholder("过滤对象...")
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
        let history_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("过滤历史...")
                .clean_on_escape()
        });
        let history_sub =
            cx.subscribe_in(&history_input, window, |_, _, ev: &InputEvent, _, cx| {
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
            history_input,
            expanded_tables: HashSet::new(),
            history_tab: HistoryTab::default(),
            structure_open: false,
            structure_requested: None,
            drag_armed: Rc::new(Cell::new(false)),
            _subscriptions: vec![input_sub, conn_sub, history_sub, app_obs],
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

        let search_row = div()
            .w_full()
            .flex_shrink_0()
            .px(px(SPACE_MD))
            .pt(px(SPACE_2XS))
            .pb(px(SPACE_SM))
            .child(sidebar_filter_input(&self.conn_search_input, tokens));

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
                    Some("点击上方 + 新建数据库连接".into()),
                    tokens,
                ))
                .into_any_element()
        } else {
            let mut list = div().flex().flex_col().pb(px(SPACE_XS));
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
                        .px(px(SPACE_LG + 2.0))
                        .pt(px(SPACE_MD))
                        .pb(px(SPACE_XS))
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_size(px(FONT_SM))
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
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
                    let endpoint = concise_connection_endpoint(&conn.jdbc_url);
                    let subtitle = if endpoint.is_empty() {
                        conn.db_type.label().to_string()
                    } else {
                        format!("{} · {endpoint}", conn.db_type.label())
                    };
                    let tip_text = format!("{} — {}", conn.name, subtitle);
                    let mut row = div()
                        .id(("dock-conn-row", ix))
                        .relative()
                        .mx(px(SPACE_SM))
                        .py(px(SPACE_XS + 1.0))
                        .px(px(SPACE_SM + 2.0))
                        .rounded(ThemeTokens::radius_md())
                        .bg(if is_active {
                            ThemeTokens::color(tokens.surface_active)
                        } else {
                            ThemeTokens::transparent()
                        })
                        .hover(move |s| s.bg(hover_bg))
                        .cursor_pointer()
                        .tooltip(move |window, cx| Tooltip::new(tip_text.clone()).build(window, cx))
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
                                .gap(px(SPACE_2XS))
                                .min_w_0()
                                .flex_1()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_SM + 2.0))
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
                                            FONT_MD,
                                            is_active,
                                        )),
                                )
                                .child(
                                    div()
                                        .pl(px(SPACE_LG + 2.0))
                                        .truncate()
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.text_muted))
                                        .child(subtitle),
                                ),
                        );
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
                                .size(px(ICON_XS))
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

        let _ = total;
        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(search_row)
            .child(body)
            .into_any_element()
    }
}

impl Render for ResourceExplorerView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, collapsed, dock_mode) = {
            let state = self.app_state.read(cx);
            (state.tokens(), state.explorer_collapsed, state.left_dock_mode)
        };

        if collapsed {
            return div().w(px(0.0)).overflow_hidden().into_any_element();
        }

        let head = self.render_sidebar_head(dock_mode, &tokens, cx);
        let conn_row = self.render_connection_row(dock_mode, &tokens, cx);
        let body = match dock_mode {
            LeftDockMode::Connections => self.render_connections_dock(&tokens, cx),
            LeftDockMode::History => self.render_history_dock(&tokens, cx),
            LeftDockMode::Explorer => self.render_explorer_body(&tokens, cx),
        };

        div()
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(head)
            .child(conn_row)
            .child(body)
            .into_any_element()
    }
}

impl ResourceExplorerView {
    /// Row 1 (`SIDEBAR_HEAD_HEIGHT`): traffic-light safe area + sidebar toggle + 3-way segmented control.
    /// The whole row is an app-owned window drag region.
    fn render_sidebar_head(
        &self,
        dock_mode: LeftDockMode,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let segment = |id: &'static str,
                       icon: IconName,
                       mode: LeftDockMode,
                       tip: &'static str,
                       cx: &mut Context<Self>| {
            segmented_icon_item(id, icon, dock_mode == mode, tokens)
                .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.app_state
                        .update(cx, |s, cx| s.set_left_dock_mode(mode, cx));
                }))
        };

        window_drag_area("sidebar-head-drag", self.drag_armed.clone())
            .w_full()
            .h(px(SIDEBAR_HEAD_HEIGHT))
            .flex_shrink_0()
            .pl(px(TRAFFIC_LIGHT_SAFE_WIDTH))
            .pr(px(SPACE_MD))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(SPACE_SM))
            .child(
                icon_button("sidebar-toggle", IconName::PanelLeft, tokens)
                    .tooltip(|window, cx| Tooltip::new("收起侧栏 (⌘B)").build(window, cx))
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.app_state.update(cx, |s, cx| s.toggle_explorer(cx));
                    })),
            )
            .child(
                segmented_trough(tokens)
                    .child(segment(
                        "sidebar-seg-explorer",
                        IconName::ListTree,
                        LeftDockMode::Explorer,
                        "对象树",
                        cx,
                    ))
                    .child(segment(
                        "sidebar-seg-connections",
                        IconName::Database,
                        LeftDockMode::Connections,
                        "连接",
                        cx,
                    ))
                    .child(segment(
                        "sidebar-seg-history",
                        IconName::Clock,
                        LeftDockMode::History,
                        "历史",
                        cx,
                    )),
            )
            .into_any_element()
    }

    /// Row 2 (`SIDEBAR_CONN_ROW_HEIGHT`): connection avatar switcher + segment-specific actions.
    fn render_connection_row(
        &self,
        dock_mode: LeftDockMode,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let (active_conn_id, explorer_schema) = {
            let s = self.app_state.read(cx);
            (s.active_connection_id, s.explorer_schema.clone())
        };
        let switcher = connection_switcher("sidebar-conn-switcher", self.app_state.clone(), tokens, cx);

        let mut actions = div()
            .flex()
            .items_center()
            .gap(px(SPACE_2XS))
            .flex_shrink_0();

        match dock_mode {
            LeftDockMode::Explorer => {
                let has_conn = active_conn_id.is_some();
                let sc_refresh = explorer_schema.clone();
                let state_for_more = self.app_state.clone();
                let sc_more = explorer_schema.clone();
                let view_weak = cx.entity().downgrade();
                let all_collapsed = self.expanded_kinds.is_empty();
                actions = actions
                    .child(
                        icon_button("sidebar-new-sql", IconName::FilePlus, tokens)
                            .tooltip(|window, cx| Tooltip::new("新建 SQL 查询 (⌥N)").build(window, cx))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(cid) = active_conn_id {
                                    this.app_state.update(cx, |s, cx| {
                                        s.open_new_sql_tab(cid, None, None, None, cx);
                                    });
                                } else {
                                    this.app_state.update(cx, |s, cx| {
                                        s.open_management(ManagementSection::Connections, cx);
                                    });
                                }
                            })),
                    )
                    .child(
                        icon_button("sidebar-refresh", IconName::RefreshCw, tokens)
                            .tooltip(|window, cx| Tooltip::new("刷新元数据").build(window, cx))
                            .when(!has_conn, |b| b.opacity(0.4))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(cid) = active_conn_id {
                                    let sc = sc_refresh.clone();
                                    this.app_state.update(cx, |_, cx| {
                                        cx.emit(WorkbenchEvent::MetadataInvalidated {
                                            connection_id: cid,
                                            schema: sc,
                                        });
                                    });
                                }
                            })),
                    )
                    .child(
                        Button::new("sidebar-more-menu")
                            .ghost()
                            .small()
                            .compact()
                            .h(px(CONTROL_SM))
                            .w(px(CONTROL_SM))
                            .icon(IconName::Ellipsis)
                            .tooltip("更多资源操作")
                            .dropdown_menu(move |menu: PopupMenu, _, _| {
                                let st_new_tbl = state_for_more.clone();
                                let st1 = state_for_more.clone();
                                let st2 = state_for_more.clone();
                                let st3 = state_for_more.clone();
                                let st_mgmt = state_for_more.clone();
                                let sc_new_tbl = sc_more.clone();
                                let sc1 = sc_more.clone();
                                let sc3 = sc_more.clone();
                                let vw = view_weak.clone();
                                menu.min_w(px(210.0))
                                    .item(
                                        PopupMenuItem::new("新建表…")
                                            .icon(IconName::FolderPlus)
                                            .disabled(!has_conn)
                                            .on_click(move |_, _, cx| {
                                                if let Some(cid) = active_conn_id {
                                                    let sc = sc_new_tbl.clone();
                                                    st_new_tbl.update(cx, |_, cx| {
                                                        cx.emit(WorkbenchEvent::OpenCreateTable {
                                                            connection_id: cid,
                                                            schema: sc,
                                                        });
                                                    });
                                                }
                                            }),
                                    )
                                    .item(
                                        PopupMenuItem::new(if all_collapsed {
                                            "展开全部分组"
                                        } else {
                                            "折叠全部分组"
                                        })
                                        .icon(if all_collapsed {
                                            IconName::ChevronsUpDown
                                        } else {
                                            IconName::ChevronsDownUp
                                        })
                                        .disabled(!has_conn)
                                        .on_click(move |_, _, cx| {
                                            let _ = vw.update(cx, |this, cx| {
                                                if this.expanded_kinds.is_empty() {
                                                    this.expand_all_groups(cx);
                                                } else {
                                                    this.collapse_all_groups(cx);
                                                }
                                            });
                                        }),
                                    )
                                    .separator()
                                    .item(
                                        PopupMenuItem::new("跳转到对象… (⌘P)")
                                            .icon(IconName::Search)
                                            .disabled(!has_conn)
                                            .on_click(move |_, _, cx| {
                                                st2.update(cx, |s, cx| s.open_object_search(cx));
                                            }),
                                    )
                                    .item(
                                        PopupMenuItem::new("ER 关系图")
                                            .icon(IconName::Sparkles)
                                            .disabled(!has_conn)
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
                                        PopupMenuItem::new("全库数据检索")
                                            .icon(IconName::Search)
                                            .disabled(!has_conn)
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
                                    .separator()
                                    .item(
                                        PopupMenuItem::new("管理数据库连接…")
                                            .icon(IconName::Settings)
                                            .on_click(move |_, _, cx| {
                                                st_mgmt.update(cx, |s, cx| {
                                                    s.open_management(
                                                        ManagementSection::Connections,
                                                        cx,
                                                    );
                                                });
                                            }),
                                    )
                            }),
                    );
            }
            LeftDockMode::Connections => {
                actions = actions.child(
                    icon_button("sidebar-conn-new", IconName::Plus, tokens)
                        .tooltip(|window, cx| Tooltip::new("管理 / 新建连接").build(window, cx))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.app_state.update(cx, |s, cx| {
                                s.open_management(ManagementSection::Connections, cx);
                            });
                        })),
                );
            }
            LeftDockMode::History => {
                actions = actions.child(
                    icon_button("sidebar-history-refresh", IconName::RefreshCw, tokens)
                        .tooltip(|window, cx| Tooltip::new("刷新历史").build(window, cx))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.app_state.update(cx, |s, cx| s.request_sidebar_history(cx));
                        })),
                );
            }
        }

        div()
            .w_full()
            .h(px(SIDEBAR_CONN_ROW_HEIGHT))
            .flex_shrink_0()
            .pl(px(SPACE_XS))
            .pr(px(SPACE_MD))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(SPACE_SM))
            .child(div().min_w_0().flex_1().overflow_hidden().child(switcher))
            .child(actions)
            .into_any_element()
    }

    /// Object-tree segment: filter + schema chip, collapsible tree and the bottom "结构" section.
    fn render_explorer_body(&mut self, tokens: &ThemeTokens, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let (active_conn_id, explorer_schema, catalog, active_tab_id) = {
            let state = self.app_state.read(cx);
            (
                state.active_connection_id,
                state.explorer_schema.clone(),
                state.active_catalog().cloned(),
                state.active_tab_id.clone(),
            )
        };

        let Some(cid) = active_conn_id else {
            let hover_bg = ThemeTokens::color(tokens.surface_hover);
            return div()
                .flex_1()
                .min_h_0()
                .p(px(SPACE_MD))
                .child(
                    div()
                        .id("explorer-empty-conn-cta")
                        .w_full()
                        .h(px(ROW_LIST))
                        .px(px(SPACE_MD))
                        .rounded(ThemeTokens::radius_md())
                        .flex()
                        .items_center()
                        .gap(px(SPACE_MD))
                        .text_size(px(FONT_MD))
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
                                .size(px(ICON_SM))
                                .flex_shrink_0()
                                .text_color(ThemeTokens::color(tokens.text_muted)),
                        )
                        .child(div().truncate().child("连接数据库")),
                )
                .into_any_element();
        };

        let keyword = self.search_input.read(cx).value().trim().to_lowercase();
        let cat_ref = catalog.as_ref();
        let schemas = cat_ref.map(|c| c.schemas.clone()).unwrap_or_default();
        let schema_label = explorer_schema
            .clone()
            .unwrap_or_else(|| "默认".to_string());
        let schema_tip = format!(
            "浏览 Schema：{schema_label}（切换侧栏对象树，不影响 SQL 执行 Schema）"
        );
        let schema_is_system = explorer_schema.as_deref().is_some_and(is_system_schema);
        let cur_explorer_schema = explorer_schema.clone();
        let state_for_schema = self.app_state.clone();

        let schema_chip = Button::new("explorer-schema-select")
            .ghost()
            .small()
            .h(px(CONTROL_SM))
            .bg(ThemeTokens::color(tokens.surface_inset))
            .rounded(ThemeTokens::radius_md())
            .dropdown_caret(true)
            .tooltip(schema_tip)
            .child(
                div()
                    .max_w(px(76.0))
                    .min_w_0()
                    .overflow_hidden()
                    .truncate()
                    .text_size(px(FONT_MD))
                    .text_color(ThemeTokens::color(if schema_is_system {
                        tokens.text_disabled
                    } else {
                        tokens.text_secondary
                    }))
                    .child(schema_label),
            )
            .dropdown_menu(move |mut menu: PopupMenu, _window, _cx| {
                menu = menu.min_w(px(200.0)).max_h(px(320.0)).scrollable(true);
                if schemas.is_empty() {
                    return menu.item(PopupMenuItem::new("暂无可用 Schema").disabled(true));
                }
                let (system, user): (Vec<&String>, Vec<&String>) =
                    schemas.iter().partition(|s| is_system_schema(s));
                for sc in user {
                    let sc_val = sc.clone();
                    let st = state_for_schema.clone();
                    let checked = cur_explorer_schema.as_deref() == Some(sc.as_str());
                    menu = menu.item(
                        PopupMenuItem::new(sc.clone())
                            .checked(checked)
                            .on_click(move |_, _, cx| {
                                st.update(cx, |s, cx| {
                                    s.set_explorer_schema(Some(sc_val.clone()), cx)
                                });
                            }),
                    );
                }
                if !system.is_empty() {
                    menu = menu.separator().label("系统 Schema");
                    for sc in system {
                        let sc_val = sc.clone();
                        let st = state_for_schema.clone();
                        let checked = cur_explorer_schema.as_deref() == Some(sc.as_str());
                        menu = menu.item(
                            PopupMenuItem::new(sc.clone())
                                .checked(checked)
                                .on_click(move |_, _, cx| {
                                    st.update(cx, |s, cx| {
                                        s.set_explorer_schema(Some(sc_val.clone()), cx)
                                    });
                                }),
                        );
                    }
                }
                menu
            });

        let filter_bar = div()
            .w_full()
            .flex_shrink_0()
            .px(px(SPACE_MD))
            .pt(px(SPACE_2XS))
            .pb(px(SPACE_SM))
            .flex()
            .items_center()
            .gap(px(SPACE_XS))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .child(sidebar_filter_input(&self.search_input, tokens)),
            )
            .child(div().flex_shrink_0().child(schema_chip));

        let tree_body: gpui_kit::AnyElement = if cat_ref.is_some_and(|c| c.loading) {
            div()
                .flex_1()
                .min_h_0()
                .child(PanelLoading::render("加载元数据...", tokens))
                .into_any_element()
        } else if let Some(err) = cat_ref.and_then(|c| c.error.clone()) {
            let sc_retry = explorer_schema.clone();
            div()
                .flex_1()
                .min_h_0()
                .p(px(SPACE_MD))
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
                    tokens,
                ))
                .into_any_element()
        } else {
            let cat = catalog.clone().unwrap_or_default();
            self.render_collapsible_tree(
                cid,
                explorer_schema.clone(),
                &cat,
                &keyword,
                active_tab_id.as_ref(),
                tokens,
                cx,
            )
            .into_any_element()
        };

        let total_tables = cat_ref.map_or(0, |c| c.tables.len());
        let total_views = cat_ref.map_or(0, |c| c.views.len() + c.materialized_views.len());
        let loaded_total = cat_ref.map_or(0, SchemaCatalog::loaded_count);
        let server_total = cat_ref.map_or(0, |c| c.total_count);
        let has_more = cat_ref.is_some_and(|c| c.has_more);
        let summary = if has_more && server_total > loaded_total {
            format!("{loaded_total} / {server_total}")
        } else if total_views > 0 {
            format!("{total_tables} 表 · {total_views} 视图")
        } else {
            format!("{total_tables} 表")
        };

        let structure = self.render_structure_section(active_tab_id.as_ref(), summary, tokens, cx);

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(filter_bar)
            .child(tree_body)
            .child(structure)
            .into_any_element()
    }

    /// Winc "大纲"-style collapsible bottom section showing the active table's columns.
    fn render_structure_section(
        &mut self,
        active_tab_id: Option<&DocumentTabId>,
        summary: String,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let target: Option<TableColumnCacheKey> = match active_tab_id {
            Some(DocumentTabId::TableData {
                connection_id,
                schema,
                table,
            }) => Some(TableColumnCacheKey::new(*connection_id, schema.clone(), table)),
            Some(DocumentTabId::ObjectDetail {
                connection_id,
                schema,
                name,
                ..
            }) => Some(TableColumnCacheKey::new(*connection_id, schema.clone(), name)),
            _ => None,
        };
        let target_label = match active_tab_id {
            Some(DocumentTabId::TableData { table, .. }) => Some(table.clone()),
            Some(DocumentTabId::ObjectDetail { name, .. }) => Some(name.clone()),
            _ => None,
        };
        let entry = target
            .as_ref()
            .and_then(|k| self.app_state.read(cx).explorer_table_columns.get(k).cloned());

        // Fetch once per target when the section is open and nothing is cached yet.
        if self.structure_open
            && let Some(key) = target.clone()
            && entry.is_none()
            && self.structure_requested.as_ref() != Some(&key)
        {
            self.structure_requested = Some(key.clone());
            let tbl = target_label.clone().unwrap_or_default();
            let st = self.app_state.clone();
            cx.defer(move |cx| {
                st.update(cx, |_, cx| {
                    cx.emit(WorkbenchEvent::LoadExplorerTableColumns {
                        connection_id: key.connection_id,
                        schema: key.schema.clone(),
                        table: tbl,
                    });
                });
            });
        }

        let open = self.structure_open;
        let hover_bg = ThemeTokens::color(tokens.surface_hover);
        let trailing_meta: Option<String> = match (&target_label, &entry) {
            (Some(_), Some(e)) if !e.loading && e.error.is_none() && !e.columns.is_empty() => {
                Some(format!("{} 列", e.columns.len()))
            }
            (Some(_), _) => None,
            (None, _) => Some(summary),
        };
        let header_tip = target_label
            .as_ref()
            .map(|t| format!("结构 · {t}"))
            .unwrap_or_else(|| "展开或收起当前表结构".to_string());
        let mut header = div()
            .id("sidebar-structure-toggle")
            .w_full()
            .h(px(ROW_MENU))
            .flex_shrink_0()
            .px(px(SPACE_MD))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(SPACE_SM))
            .cursor_pointer()
            .tooltip(move |window, cx| Tooltip::new(header_tip.clone()).build(window, cx))
            .hover(move |s| s.bg(hover_bg))
            .on_click(cx.listener(|this, _, _, cx| {
                this.structure_open = !this.structure_open;
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .min_w_0()
                    .flex_1()
                    .overflow_hidden()
                    .child(
                        Icon::new(if open {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        })
                        .size(px(ICON_XS))
                        .flex_shrink_0()
                        .text_color(ThemeTokens::color(tokens.text_muted)),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(FONT_MD))
                            .text_color(ThemeTokens::color(tokens.text_secondary))
                            .child("结构"),
                    )
                    .children(target_label.clone().map(|t| {
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .truncate()
                            .text_size(px(FONT_MD))
                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                            .text_color(ThemeTokens::color(tokens.text))
                            .child(format!("· {t}"))
                    })),
            );
        if let Some(meta) = trailing_meta {
            header = header.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(FONT_SM))
                    .text_color(ThemeTokens::color(tokens.text_muted))
                    .child(meta),
            );
        }

        let mut section = div()
            .w_full()
            .flex_shrink_0()
            .border_t_1()
            .border_color(ThemeTokens::color(tokens.border))
            .flex()
            .flex_col()
            .child(header);

        if open {
            let body: gpui_kit::AnyElement = match (target_label, entry) {
                (None, _) => div()
                    .px(px(SPACE_XL))
                    .py(px(SPACE_MD))
                    .text_size(px(FONT_SM))
                    .text_color(ThemeTokens::color(tokens.text_muted))
                    .child("打开一张表以查看其结构")
                    .into_any_element(),
                (Some(_), None) => div()
                    .h(px(64.0))
                    .child(PanelLoading::render("加载列…", tokens))
                    .into_any_element(),
                (Some(_), Some(e)) if e.loading => div()
                    .h(px(64.0))
                    .child(PanelLoading::render("加载列…", tokens))
                    .into_any_element(),
                (Some(_), Some(e)) if e.error.is_some() => div()
                    .px(px(SPACE_MD))
                    .py(px(SPACE_SM))
                    .child(ErrorBanner::render(
                        "sidebar-structure-retry",
                        e.error.clone().unwrap_or_default(),
                        Some(cx.listener(|this, _, _, cx| {
                            this.structure_requested = None;
                            cx.notify();
                        })),
                        tokens,
                    ))
                    .into_any_element(),
                (Some(_), Some(e)) => {
                    let mut list = div().flex().flex_col().pb(px(SPACE_XS));
                    for (ix, col) in e.columns.iter().enumerate() {
                        let name = col.name.clone();
                        let col_hover = ThemeTokens::color(tokens.surface_hover);
                        let mut row = div()
                            .id(("sidebar-structure-col", ix))
                            .h(px(ROW_TREE))
                            .mx(px(SPACE_SM))
                            .px(px(SPACE_SM + 2.0))
                            .rounded(ThemeTokens::radius_md())
                            .flex()
                            .items_center()
                            .gap(px(SPACE_SM))
                            .cursor_pointer()
                            .hover(move |s| s.bg(col_hover))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let text = name.clone();
                                this.app_state.update(cx, |_, cx| {
                                    cx.emit(WorkbenchEvent::InsertTextIntoActiveSql(text));
                                });
                            }))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text))
                                    .child(col.name.clone()),
                            );
                        if col.primary_key {
                            row = row.child(key_badge("PK", tokens));
                        }
                        if col.foreign_key {
                            row = row.child(key_badge("FK", tokens));
                        }
                        row = row.child(
                            div()
                                .flex_shrink_0()
                                .max_w(px(96.0))
                                .truncate()
                                .text_size(px(FONT_SM))
                                .text_color(ThemeTokens::color(tokens.text_muted))
                                .child(col.type_name.clone()),
                        );
                        list = list.child(row);
                    }
                    div()
                        .id("sidebar-structure-scroll")
                        .max_h(px(220.0))
                        .overflow_y_scrollbar()
                        .child(list)
                        .into_any_element()
                }
            };
            section = section.child(body);
        }
        section.into_any_element()
    }

    /// "历史" segment: recent SQL history + recent objects + favorites.
    fn render_history_dock(&mut self, tokens: &ThemeTokens, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let (records, loading, error, active_conn_id, fav_objects, recent_objects, active_tab_id) = {
            let s = self.app_state.read(cx);
            (
                s.sidebar_history.clone(),
                s.sidebar_history_loading,
                s.sidebar_history_error.clone(),
                s.active_connection_id,
                s.favorite_objects.clone(),
                s.recent_objects.clone(),
                s.active_tab_id.clone(),
            )
        };
        let kw = self.history_input.read(cx).value().trim().to_lowercase();
        let cid = active_conn_id.unwrap_or_default();

        let pill = |id: &'static str, label: String, tab: HistoryTab, current: HistoryTab, cx: &mut Context<Self>| {
            let active = tab == current;
            let hover_bg = ThemeTokens::color(tokens.surface_hover);
            div()
                .id(id)
                .h(px(CONTROL_SM))
                .px(px(SPACE_MD))
                .rounded(ThemeTokens::radius_md())
                .flex()
                .items_center()
                .text_size(px(FONT_SM))
                .text_color(ThemeTokens::color(if active {
                    tokens.text
                } else {
                    tokens.text_muted
                }))
                .when(active, |d| {
                    d.bg(ThemeTokens::color(tokens.surface_active))
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                })
                .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.history_tab = tab;
                    cx.notify();
                }))
                .child(label)
        };
        let current = self.history_tab;
        let fav_count = fav_objects.iter().filter(|o| o.connection_id == cid).count();
        let recent_count = recent_objects.iter().filter(|o| o.connection_id == cid).count();

        let top = div()
            .w_full()
            .flex_shrink_0()
            .px(px(SPACE_MD))
            .pt(px(SPACE_2XS))
            .pb(px(SPACE_SM))
            .flex()
            .flex_col()
            .gap(px(SPACE_SM))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_2XS))
                    .child(pill("hist-tab-queries", "查询".into(), HistoryTab::Queries, current, cx))
                    .child(pill(
                        "hist-tab-recent",
                        if recent_count > 0 { format!("最近 {recent_count}") } else { "最近".into() },
                        HistoryTab::Recent,
                        current,
                        cx,
                    ))
                    .child(pill(
                        "hist-tab-fav",
                        if fav_count > 0 { format!("收藏 {fav_count}") } else { "收藏".into() },
                        HistoryTab::Favorites,
                        current,
                        cx,
                    )),
            )
            .child(sidebar_filter_input(&self.history_input, tokens));

        let to_items = |objs: &[ObjectRef]| -> Vec<CatalogObjectItem> {
            objs.iter()
                .filter(|o| {
                    o.connection_id == cid
                        && (kw.is_empty() || o.object_name.to_lowercase().contains(&kw))
                })
                .map(|o| CatalogObjectItem {
                    connection_id: o.connection_id,
                    schema: o.schema_name.clone(),
                    name: o.object_name.clone(),
                    object_type: o.object_type.clone(),
                    kind: object_type_to_kind(&o.object_type),
                    comment: None,
                })
                .collect()
        };

        let body: gpui_kit::AnyElement = match current {
            HistoryTab::Recent | HistoryTab::Favorites => {
                let items = if current == HistoryTab::Recent {
                    to_items(&recent_objects)
                } else {
                    to_items(&fav_objects)
                };
                if active_conn_id.is_none() {
                    div()
                        .flex_1()
                        .min_h_0()
                        .child(PanelEmpty::render(IconName::Database, "尚未选择连接", None, tokens))
                        .into_any_element()
                } else if items.is_empty() {
                    div()
                        .flex_1()
                        .min_h_0()
                        .child(PanelEmpty::render(
                            if current == HistoryTab::Recent { IconName::Clock } else { IconName::Star },
                            if current == HistoryTab::Recent { "暂无最近访问" } else { "暂无收藏对象" },
                            None,
                            tokens,
                        ))
                        .into_any_element()
                } else {
                    self.render_flat_list(&items, active_tab_id.as_ref(), tokens, cx)
                        .into_any_element()
                }
            }
            HistoryTab::Queries => {
                if loading && records.is_empty() {
                    div()
                        .flex_1()
                        .min_h_0()
                        .child(PanelLoading::render("加载查询历史...", tokens))
                        .into_any_element()
                } else if let Some(err) = error {
                    div()
                        .flex_1()
                        .min_h_0()
                        .p(px(SPACE_MD))
                        .child(ErrorBanner::render(
                            "sidebar-history-retry",
                            err,
                            Some(cx.listener(|this, _, _, cx| {
                                this.app_state.update(cx, |s, cx| s.request_sidebar_history(cx));
                            })),
                            tokens,
                        ))
                        .into_any_element()
                } else {
                    let filtered: Vec<&zql_store::SqlHistoryRecord> = records
                        .iter()
                        .filter(|r| kw.is_empty() || r.sql_text.to_lowercase().contains(&kw))
                        .collect();
                    if filtered.is_empty() {
                        div()
                            .flex_1()
                            .min_h_0()
                            .child(PanelEmpty::render(
                                IconName::Clock,
                                if kw.is_empty() { "暂无查询历史" } else { "无匹配的历史查询" },
                                Some("执行过的 SQL 会出现在这里".into()),
                                tokens,
                            ))
                            .into_any_element()
                    } else {
                        let mut list = div().flex().flex_col().pb(px(SPACE_XS));
                        for (ix, rec) in filtered.into_iter().enumerate() {
                            list = list.child(self.render_history_row(ix, rec, tokens, cx));
                        }
                        div()
                            .id("sidebar-history-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scrollbar()
                            .child(list)
                            .into_any_element()
                    }
                }
            }
        };

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(top)
            .child(body)
            .into_any_element()
    }

    fn render_history_row(
        &self,
        ix: usize,
        rec: &zql_store::SqlHistoryRecord,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let first_line = rec
            .sql_text
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("")
            .chars()
            .take(160)
            .collect::<String>();
        let ok = rec.status.eq_ignore_ascii_case("success") || rec.status.eq_ignore_ascii_case("ok");
        let when = rec
            .created_at
            .get(5..16)
            .map(|s| s.replace('T', " "))
            .unwrap_or_else(|| rec.created_at.clone());
        let meta = format!("{when} · {} ms", rec.elapsed_ms);
        let sql = rec.sql_text.clone();
        let conn_id = rec.connection_id;
        let hover_bg = ThemeTokens::color(tokens.surface_hover);
        div()
            .id(("sidebar-history-row", ix))
            .mx(px(SPACE_SM))
            .px(px(SPACE_SM + 2.0))
            .py(px(SPACE_XS + 1.0))
            .rounded(ThemeTokens::radius_md())
            .flex()
            .flex_col()
            .gap(px(SPACE_2XS))
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .tooltip({
                let full = rec.sql_text.chars().take(600).collect::<String>();
                move |window, cx| Tooltip::new(full.clone()).build(window, cx)
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                let sql_text = sql.clone();
                this.app_state.update(cx, |_, cx| {
                    cx.emit(WorkbenchEvent::OpenSqlWithScript {
                        connection_id: conn_id,
                        schema: None,
                        title: "历史查询".to_string(),
                        sql: sql_text,
                    });
                });
            }))
            .child(
                div()
                    .truncate()
                    .font_family("monospace")
                    .text_size(px(FONT_SM))
                    .text_color(ThemeTokens::color(tokens.text))
                    .child(first_line),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_SM))
                    .child(status_dot(if ok { tokens.success } else { tokens.danger }))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(FONT_SM))
                            .text_color(ThemeTokens::color(tokens.text_muted))
                            .child(meta),
                    ),
            )
            .into_any_element()
    }
}

/// System catalogs rendered dimmed / grouped last (Winc greys out ignored folders the same way).
pub fn is_system_schema(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "pg_catalog"
            | "information_schema"
            | "pg_toast"
            | "mysql"
            | "performance_schema"
            | "sys"
            | "system"
            | "ctxsys"
            | "mdsys"
            | "xdb"
            | "outln"
            | "sysdba"
            | "sysaudit"
            | "syssso"
    ) || name.starts_with("pg_temp")
        || name.starts_with("pg_toast_temp")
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
        let mut tree = div().flex().flex_col().pb(px(SPACE_XS));
        let mut any_rendered = false;
        let mut row_seq = 0usize;
        let load_more_host_kind = if !cat.tables.is_empty() {
            ExplorerObjectKind::Tables
        } else {
            ExplorerObjectKind::ALL
                .into_iter()
                .max_by_key(|k| k.items(cat).len())
                .filter(|k| !k.items(cat).is_empty())
                .unwrap_or(ExplorerObjectKind::Tables)
        };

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

            let hosts_load_more = cat.has_more && kind == load_more_host_kind;
            // Always show TABLES group when not searching; hide empty non-table groups unless hosting load-more
            if matched.is_empty() && !hosts_load_more && (searching || kind != ExplorerObjectKind::Tables) {
                continue;
            }
            any_rendered = true;
            let expanded = searching || self.expanded_kinds.contains(&kind);
            let hover_bg = ThemeTokens::color(tokens.surface_hover);

            let group_header = div()
                .id(SharedString::from(format!("tree-grp-{kind:?}")))
                .h(px(ROW_TREE))
                .mx(px(SPACE_SM))
                .px(px(SPACE_XS))
                .rounded(ThemeTokens::radius_md())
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
                        .gap(px(SPACE_XS))
                        .child(
                            Icon::new(if expanded {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .size(px(ICON_XS))
                            .text_color(ThemeTokens::color(tokens.text_muted)),
                        )
                        .child(
                            Icon::new(kind.icon())
                                .size(px(ICON_SM))
                                .text_color(ThemeTokens::color(kind_icon_color(kind, tokens))),
                        )
                        .child(
                            div()
                                .text_size(px(FONT_MD))
                                .text_color(ThemeTokens::color(tokens.text))
                                .child(kind.label()),
                        ),
                )
                .child(
                    div()
                        .text_size(px(FONT_SM))
                        .text_color(ThemeTokens::color(tokens.text_muted))
                        .child(format!("{}", matched.len())),
                );

            tree = tree.child(group_header);

            if expanded {
                if matched.is_empty() && !hosts_load_more {
                    tree = tree.child(
                        div()
                            .pl(px(SPACE_LG + SPACE_XS + 16.0 + SPACE_SM))
                            .h(px(ROW_TREE))
                            .flex()
                            .items_center()
                            .text_size(px(FONT_SM))
                            .text_color(ThemeTokens::color(tokens.text_disabled))
                            .child("暂无对象"),
                    );
                } else {
                    let mut group_rows = div().flex().flex_col();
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
                    if hosts_load_more {
                        let loaded = cat.loaded_count();
                        let remaining = cat.total_count.saturating_sub(loaded);
                        let next_page = cat.page + 1;
                        let loaded_kw = cat.loaded_keyword.clone();
                        let sc_more = explorer_schema.clone();
                        let loading_more = cat.loading_more;
                        let label = if loading_more {
                            "正在加载更多对象…".to_string()
                        } else if remaining > 0 {
                            format!("加载更多（剩余 {remaining} 个）")
                        } else {
                            "加载更多".to_string()
                        };
                        let more_hover = ThemeTokens::color(tokens.surface_hover);
                        let mut load_more_row = div()
                            .id("explorer-load-more")
                            .h(px(ROW_TREE))
                            .mx(px(SPACE_SM))
                            .pl(px(SPACE_LG + SPACE_XS + 16.0 + SPACE_SM))
                            .pr(px(SPACE_SM))
                            .rounded(ThemeTokens::radius_md())
                            .flex()
                            .items_center()
                            .gap(px(SPACE_SM))
                            .text_size(px(FONT_SM))
                            .text_color(ThemeTokens::color(if loading_more {
                                tokens.text_muted
                            } else {
                                tokens.primary
                            }))
                            .child(
                                (if loading_more {
                                    Icon::new(ComponentIconName::LoaderCircle)
                                } else {
                                    Icon::new(IconName::ChevronDown)
                                })
                                .size(px(ICON_XS))
                                .flex_shrink_0(),
                            )
                            .child(div().min_w_0().truncate().child(label));
                        if !loading_more {
                            load_more_row = load_more_row
                                .cursor_pointer()
                                .hover(move |s| s.bg(more_hover))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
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
                                    }),
                                );
                        }
                        group_rows = group_rows.child(load_more_row);
                    }
                    tree = tree.child(group_rows);
                }
            }
        }

        if searching && (cat.has_more || !cat.loaded_keyword.eq_ignore_ascii_case(keyword)) {
            let sc_search = explorer_schema;
            let kw_search = keyword.to_string();
            let search_hover = ThemeTokens::color(tokens.surface_hover);
            tree = tree.child(
                div()
                    .id("explorer-server-search")
                    .h(px(ROW_TREE))
                    .mx(px(SPACE_SM))
                    .pl(px(SPACE_LG + SPACE_XS + 16.0 + SPACE_SM))
                    .pr(px(SPACE_SM))
                    .rounded(ThemeTokens::radius_md())
                    .flex()
                    .items_center()
                    .gap(px(SPACE_SM))
                    .cursor_pointer()
                    .hover(move |s| s.bg(search_hover))
                    .text_size(px(FONT_SM))
                    .text_color(ThemeTokens::color(tokens.primary))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.app_state.update(cx, |_, cx| {
                                cx.emit(WorkbenchEvent::LoadMoreExplorerObjects {
                                    connection_id,
                                    schema: sc_search.clone(),
                                    keyword: kw_search.clone(),
                                    page: 0,
                                });
                            });
                        }),
                    )
                    .child(
                        Icon::new(IconName::Search)
                            .size(px(ICON_XS))
                            .flex_shrink_0(),
                    )
                    .child(div().min_w_0().truncate().child(format!("在服务端检索「{keyword}」"))),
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
        let mut col = div().flex().flex_col().pb(px(SPACE_XS));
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
            ThemeTokens::transparent()
        };
        let icon_color = object_icon_color(item.kind, tokens);
        let group_name = SharedString::from(format!("exp-row-g-{ix}"));

        let mut left_content = div()
            .flex()
            .items_center()
            .gap(px(SPACE_SM))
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
                    .rounded(ThemeTokens::radius_sm())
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
                        .size(px(ICON_XS))
                        .text_color(ThemeTokens::color(tokens.text_muted)),
                    ),
            );
        } else {
            left_content = left_content.child(div().w(px(16.0)).flex_shrink_0());
        }

        left_content = left_content
            .child(
                Icon::new(Self::item_icon(item))
                    .size(px(ICON_SM))
                    .flex_shrink_0()
                    .text_color(ThemeTokens::color(icon_color)),
            )
            .child(matched_text(
                &item.name,
                &search_kw,
                tokens.text,
                tokens,
                FONT_MD,
                is_active,
            ))
            .children(item.comment.as_ref().filter(|c| !c.is_empty()).map(|c| {
                div()
                    .text_size(px(FONT_SM))
                    .text_color(ThemeTokens::color(tokens.text_muted))
                    .truncate()
                    .child(c.clone())
            }));

        let mut row = div()
            .id(("explorer-obj-row", ix))
            .group(group_name.clone())
            .relative()
            .h(px(ROW_TREE))
            .mx(px(SPACE_SM))
            .pl(px(if indented { SPACE_LG + SPACE_XS } else { SPACE_XS }))
            .pr(px(SPACE_XS))
            .rounded(ThemeTokens::radius_md())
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

        // Winc/Zed-style hover-reveal row quick actions (always visible for active / starred)
        let mut quick = div()
            .flex()
            .items_center()
            .gap(px(0.0))
            .flex_shrink_0()
            .opacity(if is_active || is_fav { 1.0 } else { 0.0 })
            .group_hover(group_name, |s| s.opacity(1.0));

        if is_table {
            quick = quick
                .child(
                    Button::new(("explorer-row-struct", ix))
                        .ghost()
                        .small()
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
                        .small()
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
                .small()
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
            .ml(px(if indented { SPACE_2XL + SPACE_LG } else { SPACE_2XL + SPACE_XS }))
            .flex()
            .flex_col();

        if col_entry.loading {
            cols_box = cols_box.child(
                div()
                    .h(px(ROW_TREE))
                    .pl(px(SPACE_SM))
                    .flex()
                    .items_center()
                    .text_size(px(FONT_SM))
                    .text_color(ThemeTokens::color(tokens.text_muted))
                    .child("正在加载字段…"),
            );
        } else if let Some(err) = col_entry.error {
            cols_box = cols_box.child(
                div()
                    .pl(px(SPACE_SM))
                    .pr(px(SPACE_SM))
                    .py(px(SPACE_XS))
                    .text_size(px(FONT_SM))
                    .text_color(ThemeTokens::color(tokens.danger))
                    .truncate()
                    .child(format!("加载失败: {err}")),
            );
        } else if col_entry.columns.is_empty() {
            cols_box = cols_box.child(
                div()
                    .h(px(ROW_TREE))
                    .pl(px(SPACE_SM))
                    .flex()
                    .items_center()
                    .text_size(px(FONT_SM))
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
                    .h(px(ROW_TREE))
                    .mr(px(SPACE_SM))
                    .pl(px(SPACE_SM))
                    .pr(px(SPACE_SM))
                    .rounded(ThemeTokens::radius_md())
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(SPACE_SM))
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
                        .text_size(px(FONT_SM))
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
                        .text_size(px(FONT_SM))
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

/// Object-type icon tint (neutral tables, restrained accent per programmable object kind).
fn object_icon_color(kind: Option<SchemaObjectKind>, tokens: &ThemeTokens) -> u32 {
    match kind {
        None => tokens.text_secondary,
        Some(SchemaObjectKind::View) => tokens.object_view,
        Some(SchemaObjectKind::MaterializedView) => tokens.object_matview,
        Some(SchemaObjectKind::Procedure | SchemaObjectKind::Function) => tokens.object_routine,
        Some(SchemaObjectKind::Trigger) => tokens.object_trigger,
        Some(SchemaObjectKind::Sequence) => tokens.object_sequence,
    }
}

fn kind_icon_color(kind: ExplorerObjectKind, tokens: &ThemeTokens) -> u32 {
    match kind {
        ExplorerObjectKind::Tables => tokens.text_secondary,
        ExplorerObjectKind::Views => tokens.object_view,
        ExplorerObjectKind::MaterializedViews => tokens.object_matview,
        ExplorerObjectKind::Sequences => tokens.object_sequence,
        ExplorerObjectKind::Triggers => tokens.object_trigger,
        ExplorerObjectKind::Procedures | ExplorerObjectKind::Functions => tokens.object_routine,
    }
}

/// Compact `CONTROL_SM` (24px) recessed sidebar filter input matching adjacent `CONTROL_SM` chips.
/// (`Input::h` in gpui-kit is multi-line only, so the 24px well is enforced on the outer wrapper.)
fn sidebar_filter_input(input: &Entity<InputState>, tokens: &ThemeTokens) -> gpui_kit::Div {
    div()
        .w_full()
        .h(px(CONTROL_SM))
        .rounded(ThemeTokens::radius_md())
        .bg(ThemeTokens::color(tokens.surface_inset))
        .overflow_hidden()
        .flex()
        .items_center()
        .child(
            gpui_kit::Styled::h(Input::new(input).small(), px(CONTROL_SM))
                .py_0()
                .appearance(false)
                .prefix(
                    Icon::new(IconName::Search)
                        .size(px(ICON_SM))
                        .text_color(ThemeTokens::color(tokens.text_muted)),
                )
                .cleanable(true),
        )
}

/// Extract a concise `host:port/db` or file basename from a JDBC URI for compact sidebar rows.
fn concise_connection_endpoint(jdbc_url: &str) -> String {
    let raw = jdbc_url.trim().trim_start_matches("jdbc:");
    let without_query = raw.split('?').next().unwrap_or(raw);
    if let Some(rest) = without_query.strip_prefix("sqlite:") {
        let path = rest.trim_start_matches('/');
        if path.is_empty() || path.starts_with(":memory:") {
            return "memory".to_string();
        }
        return std::path::Path::new(rest)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| rest.to_string());
    }
    if let Some((_, after_scheme)) = without_query.split_once("://") {
        let clean = after_scheme
            .rsplit_once('@')
            .map(|(_, host_part)| host_part)
            .unwrap_or(after_scheme);
        return clean.trim_end_matches('/').to_string();
    }
    without_query.chars().take(36).collect()
}
