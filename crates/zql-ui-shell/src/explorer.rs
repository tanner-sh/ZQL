use crate::{
    header::connection_switcher,
    primitives::{
        ErrorBanner, PanelEmpty, PanelLoading, icon_button, key_badge, matched_text,
        window_drag_area,
    },
    state::{
        AppState, CatalogObjectItem, DocumentTab, DocumentTabId, SchemaCatalog,
        TableColumnCacheKey, WorkbenchEvent, is_system_schema,
    },
    theme::{
        BADGE_HEIGHT, CONTROL_SM, FONT_MD, FONT_SM, FONT_XS, ICON_SM, ICON_XS, ROW_LIST, ROW_MENU,
        ROW_TREE, SIDEBAR_CONN_ROW_HEIGHT, SIDEBAR_HEAD_HEIGHT, SPACE_2XL, SPACE_2XS, SPACE_LG,
        SPACE_MD, SPACE_SM, SPACE_XL, SPACE_XS, TRAFFIC_LIGHT_SAFE_WIDTH, ThemeTokens,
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
use zql_core::{ManagementSection, SchemaObjectKind};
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

/// Winc floating sidebar panel content:
/// - Row 1: traffic-light safe area + sidebar toggle + window drag region + explorer actions
/// - Row 2: full-width connection monogram switcher
/// - Body: filter + schema chip, collapsible object tree (with on-demand "收藏" group) & bottom "结构" section
pub struct ResourceExplorerView {
    app_state: Entity<AppState>,
    search_input: Entity<InputState>,
    expanded_kinds: HashSet<ExplorerObjectKind>,
    favorites_expanded: bool,
    expanded_tables: HashSet<TableColumnCacheKey>,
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
        let app_obs = cx.observe(&app_state, |_, _, cx| cx.notify());

        let mut expanded_kinds = HashSet::new();
        expanded_kinds.insert(ExplorerObjectKind::Tables);
        expanded_kinds.insert(ExplorerObjectKind::Views);

        Self {
            app_state,
            search_input,
            expanded_kinds,
            favorites_expanded: true,
            expanded_tables: HashSet::new(),
            structure_open: false,
            structure_requested: None,
            drag_armed: Rc::new(Cell::new(false)),
            _subscriptions: vec![input_sub, app_obs],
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

}

impl Render for ResourceExplorerView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, collapsed) = {
            let state = self.app_state.read(cx);
            (state.tokens(), state.explorer_collapsed)
        };

        if collapsed {
            return div().w(px(0.0)).overflow_hidden().into_any_element();
        }

        let head = self.render_sidebar_head(&tokens, cx);
        let conn_row = self.render_connection_row(&tokens, cx);
        let body = self.render_explorer_body(&tokens, cx);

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
    /// Row 1 (`SIDEBAR_HEAD_HEIGHT`): traffic-light safe area + sidebar toggle + drag region + explorer actions.
    fn render_sidebar_head(
        &self,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let (active_conn_id, explorer_schema) = {
            let s = self.app_state.read(cx);
            (s.active_connection_id, s.explorer_schema.clone())
        };
        let has_conn = active_conn_id.is_some();
        let sc_refresh = explorer_schema.clone();
        let state_for_more = self.app_state.clone();
        let sc_more = explorer_schema.clone();
        let view_weak = cx.entity().downgrade();
        let all_collapsed = self.expanded_kinds.is_empty();

        let actions = div()
            .flex()
            .items_center()
            .gap(px(SPACE_2XS))
            .flex_shrink_0()
            .child(
                icon_button("sidebar-new-sql", IconName::FilePlus, tokens)
                    .tooltip(|window, cx| Tooltip::new("新建 SQL 查询 (⌥N)").build(window, cx))
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(cid) = active_conn_id {
                            this.app_state.update(cx, |s, cx| {
                                let sc = s.explorer_schema.clone();
                                s.open_new_sql_tab(cid, sc, None, None, cx);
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
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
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
                div()
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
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
                    ),
            );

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
            .child(actions)
            .into_any_element()
    }

    /// Row 2 (`SIDEBAR_CONN_ROW_HEIGHT`): full-width connection avatar switcher.
    fn render_connection_row(
        &self,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let switcher =
            connection_switcher("sidebar-conn-switcher", self.app_state.clone(), tokens, cx);

        div()
            .w_full()
            .h(px(SIDEBAR_CONN_ROW_HEIGHT))
            .flex_shrink_0()
            .px(px(SPACE_SM))
            .flex()
            .items_center()
            .child(div().w_full().min_w_0().overflow_hidden().child(switcher))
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
            .border_1()
            .border_color(ThemeTokens::color(tokens.border_subtle))
            .rounded(ThemeTokens::radius_md())
            .dropdown_caret(true)
            .tooltip(schema_tip)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .min_w_0()
                    .child(
                        Icon::new(IconName::Layers)
                            .size(px(ICON_XS))
                            .flex_shrink_0()
                            .text_color(ThemeTokens::color(if schema_is_system {
                                tokens.text_disabled
                            } else {
                                tokens.primary
                            })),
                    )
                    .child(
                        div()
                            .max_w(px(74.0))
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
                    ),
            )
            .dropdown_menu(move |mut menu: PopupMenu, _window, _cx| {
                menu = menu.min_w(px(210.0)).max_h(px(320.0)).scrollable(true);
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
                    menu = menu.separator().label("系统 Schema (SYS)");
                    for sc in system {
                        let sc_val = sc.clone();
                        let st = state_for_schema.clone();
                        let checked = cur_explorer_schema.as_deref() == Some(sc.as_str());
                        menu = menu.item(
                            PopupMenuItem::new(format!("{sc} · SYS"))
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
            .bg(ThemeTokens::color(tokens.surface_subtle))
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
                        if !col.nullable && !col.primary_key {
                            row = row.child(key_badge("NN", tokens));
                        }
                        let type_accent = tokens.sql_type_accent(&col.type_name);
                        row = row.child(
                            div()
                                .flex_shrink_0()
                                .max_w(px(96.0))
                                .truncate()
                                .font_family("monospace")
                                .text_size(px(FONT_XS))
                                .text_color(ThemeTokens::color(type_accent))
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

        // On-demand "收藏" group at top of the tree (shown only when this connection has starred objects).
        let fav_items: Vec<CatalogObjectItem> = {
            let favs = self.app_state.read(cx).favorite_objects.clone();
            favs.into_iter()
                .filter(|o| {
                    o.connection_id == connection_id
                        && (!searching || o.object_name.to_lowercase().contains(keyword))
                })
                .map(|o| {
                    let comment = cat
                        .all_items()
                        .into_iter()
                        .find(|it| {
                            it.schema == o.schema_name
                                && it.name.eq_ignore_ascii_case(&o.object_name)
                        })
                        .and_then(|it| it.comment.clone());
                    CatalogObjectItem {
                        connection_id: o.connection_id,
                        schema: o.schema_name,
                        name: o.object_name,
                        kind: object_type_to_kind(&o.object_type),
                        object_type: o.object_type,
                        comment,
                    }
                })
                .collect()
        };
        if !fav_items.is_empty() {
            any_rendered = true;
            let fav_expanded = searching || self.favorites_expanded;
            let hover_bg = ThemeTokens::color(tokens.surface_hover);
            tree = tree.child(
                div()
                    .id("tree-grp-favorites")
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
                        cx.listener(|this, _, _, cx| {
                            this.favorites_expanded = !this.favorites_expanded;
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_XS))
                            .child(
                                Icon::new(if fav_expanded {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .size(px(ICON_XS))
                                .text_color(ThemeTokens::color(tokens.text_muted)),
                            )
                            .child(
                                Icon::new(IconName::Star)
                                    .size(px(ICON_SM))
                                    .text_color(ThemeTokens::color(tokens.warning)),
                            )
                            .child(
                                div()
                                    .text_size(px(FONT_MD))
                                    .text_color(ThemeTokens::color(tokens.text))
                                    .child("收藏"),
                            ),
                    )
                    .child(
                        div()
                            .h(px(BADGE_HEIGHT - SPACE_2XS))
                            .px(px(SPACE_XS + 1.0))
                            .rounded(ThemeTokens::radius_xs())
                            .bg(ThemeTokens::color_alpha(tokens.warning, 0.14))
                            .flex()
                            .items_center()
                            .font_family("monospace")
                            .text_size(px(FONT_XS))
                            .text_color(ThemeTokens::color(tokens.warning))
                            .child(format!("{}", fav_items.len())),
                    ),
            );
            if fav_expanded {
                let mut fav_rows = div().flex().flex_col();
                for item in &fav_items {
                    fav_rows = fav_rows.child(self.render_object_row(
                        row_seq,
                        item,
                        active_tab_id,
                        tokens,
                        true,
                        cx,
                    ));
                    row_seq += 1;
                }
                tree = tree.child(fav_rows);
            }
        }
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
                        .h(px(BADGE_HEIGHT - SPACE_2XS))
                        .px(px(SPACE_XS + 1.0))
                        .rounded(ThemeTokens::radius_xs())
                        .bg(ThemeTokens::color(tokens.surface_inset))
                        .flex()
                        .items_center()
                        .font_family("monospace")
                        .text_size(px(FONT_XS))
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
        let active_bg = ThemeTokens::color_alpha(
            tokens.primary,
            if tokens.mode.is_dark() { 0.16 } else { 0.10 },
        );
        let active_border = ThemeTokens::color_alpha(
            tokens.primary,
            if tokens.mode.is_dark() { 0.30 } else { 0.20 },
        );
        let hover_bg = if is_active {
            active_bg
        } else {
            ThemeTokens::color(tokens.surface_hover)
        };
        let quick_overlay_bg = if is_active {
            ThemeTokens::color(tokens.surface_active)
        } else {
            ThemeTokens::color(tokens.surface_hover)
        };
        let row_bg = if is_active {
            active_bg
        } else {
            ThemeTokens::transparent()
        };
        let icon_color = object_icon_color(item.kind, tokens);
        let group_name = SharedString::from(format!("exp-row-g-{ix}"));
        let row_tooltip = match item.comment.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
            Some(c) => format!("{} — {c}", item.name),
            None => item.name.clone(),
        };

        let mut left_content = div()
            .flex()
            .items_center()
            .gap(px(SPACE_XS + 1.0))
            .min_w_0()
            .flex_1()
            .overflow_hidden();

        if is_table {
            let cid_exp = item.connection_id;
            let sc_exp = item.schema.clone();
            let tbl_exp = item.name.clone();
            let chev_hover = ThemeTokens::color(tokens.surface_active);
            left_content = left_content.child(
                div()
                    .id(("explorer-tbl-exp", ix))
                    .w(px(14.0))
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
            left_content = left_content.child(div().w(px(14.0)).flex_shrink_0());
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
            .children(item.comment.as_ref().map(|c| c.trim()).filter(|c| !c.is_empty()).map(|c| {
                // `flex_1()` (flex-basis: 0%) guarantees the object name takes priority
                // up to full row width; the comment cleanly fills only remaining space.
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .truncate()
                    .text_size(px(FONT_SM))
                    .text_color(ThemeTokens::color(tokens.text_muted))
                    .child(c.to_string())
            }));

        let mut row = div()
            .id(("explorer-obj-row", ix))
            .group(group_name.clone())
            .relative()
            .h(px(ROW_TREE))
            .mx(px(SPACE_SM))
            .pl(px(if indented { SPACE_MD + SPACE_XS } else { SPACE_XS }))
            .pr(px(SPACE_XS))
            .rounded(ThemeTokens::radius_md())
            .bg(row_bg)
            .when(is_active, |d| {
                d.border_1().border_color(active_border).child(
                    div()
                        .absolute()
                        .left(px(1.0))
                        .top(px(5.0))
                        .bottom(px(5.0))
                        .w(px(2.0))
                        .rounded(px(1.0))
                        .bg(ThemeTokens::color(tokens.primary)),
                )
            })
            .flex()
            .items_center()
            .gap(px(SPACE_XS))
            .overflow_hidden()
            .cursor_pointer()
            .tooltip(move |window, cx| Tooltip::new(row_tooltip.clone()).build(window, cx))
            .hover(move |s| s.bg(hover_bg))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.open_item_primary(&item_click, cx);
                }),
            )
            .child(left_content);

        // Compact indicator for starred rows when not hovered (zero width for non-starred rows).
        if is_fav {
            row = row.child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .group_hover(group_name.clone(), |s| s.opacity(0.0))
                    .child(
                        Icon::new(IconName::Star)
                            .size(px(ICON_XS))
                            .text_color(ThemeTokens::color(tokens.warning)),
                    ),
            );
        }

        // Overlay quick actions: 0px layout footprint at rest so object names get full sidebar width,
        // revealing cleanly with matching hover background on row hover.
        let mut quick = div()
            .absolute()
            .right(px(SPACE_2XS))
            .top_0()
            .bottom_0()
            .pl(px(SPACE_SM))
            .rounded_r(ThemeTokens::radius_md())
            .flex()
            .items_center()
            .gap(px(0.0))
            .opacity(0.0)
            .group_hover(group_name, move |s| s.opacity(1.0).bg(quick_overlay_bg));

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
                                tokens.primary
                            }))
                            .flex_shrink_0(),
                    );
                }
                let type_accent = tokens.sql_type_accent(&col.type_name);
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
                        .font_family("monospace")
                        .text_size(px(FONT_XS))
                        .text_color(ThemeTokens::color(type_accent))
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

/// 6-object semantic icon spectrum (`None` = Table -> `object_table`).
fn object_icon_color(kind: Option<SchemaObjectKind>, tokens: &ThemeTokens) -> u32 {
    tokens.object_accent(kind)
}

fn kind_icon_color(kind: ExplorerObjectKind, tokens: &ThemeTokens) -> u32 {
    match kind {
        ExplorerObjectKind::Tables => tokens.object_table,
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
