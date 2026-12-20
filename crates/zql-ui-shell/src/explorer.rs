use crate::{
    primitives::{ErrorBanner, PanelEmpty, PanelLoading},
    state::{AppState, CatalogObjectItem, DocumentTab, DocumentTabId, SchemaCatalog, WorkbenchEvent},
    theme::{FONT_MD, FONT_SM, FONT_XS, ThemeTokens},
};
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Render, Styled as _, Subscription, Window,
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
use zql_core::{ManagementSection, SchemaObjectKind};
use zql_store::ObjectRef;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExplorerFilterTab {
    All,
    Favorites,
    Recent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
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

/// Collapsible left Resource Explorer matching ZQL `.resource-explorer`:
/// `--surface-subtle` background, `52px` title header (`资源管理器 / 数据库对象` + `刷新` + `⋯`),
/// dashed empty-connection CTA, 3-row filter block (`full-width Schema` → `[112px Object Kind | Search | +]`
/// → Segmented `全部 N | 收藏 M | 最近 K` with live counts), `30px` active-highlighted rows, and
/// `29px` `.explorer-footer`.
pub struct ResourceExplorerView {
    app_state: Entity<AppState>,
    search_input: Entity<InputState>,
    selected_kind: ExplorerObjectKind,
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
        let input_sub = cx.subscribe_in(&search_input, window, |_, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });
        let app_obs = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            app_state,
            search_input,
            selected_kind: ExplorerObjectKind::Tables,
            filter_tab: ExplorerFilterTab::All,
            _subscriptions: vec![input_sub, app_obs],
        }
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
        let (
            tokens,
            collapsed,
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

        let keyword = self.search_input.read(cx).value().trim().to_lowercase();
        let cat_ref = catalog.as_ref();
        let schemas = cat_ref.map(|c| c.schemas.clone()).unwrap_or_default();

        // 52px `.explorer-header`: 2-line title on left + `刷新` & `⋯` dropdown on right
        let state_for_more = self.app_state.clone();
        let schema_for_more = explorer_schema.clone();
        let explorer_header = div()
            .w_full()
            .h(px(52.0))
            .flex_shrink_0()
            .pl(px(12.0))
            .pr(px(10.0))
            .border_b_1()
            .border_color(ThemeTokens::color(tokens.border_subtle))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(FONT_MD))
                            .line_height(px(16.0))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(ThemeTokens::color(tokens.text))
                            .child("资源管理器"),
                    )
                    .child(
                        div()
                            .text_size(px(FONT_XS))
                            .line_height(px(14.0))
                            .text_color(ThemeTokens::color(tokens.text_secondary))
                            .child("数据库对象"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .flex_shrink_0()
                    .child(
                        Button::new("explorer-refresh")
                            .ghost()
                            .xsmall()
                            .icon(IconName::RefreshCw)
                            .label("刷新")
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
                                menu.min_w(px(210.0))
                                    .item(
                                        PopupMenuItem::new("ER 图（按当前 Schema 外键）")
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

        // No-connection dashed clickable CTA card matching ZQL
        if active_conn_id.is_none() {
            let hover_bg = ThemeTokens::color(tokens.primary_soft);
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
                            .py(px(12.0))
                            .rounded(px(8.0))
                            .bg(ThemeTokens::color(tokens.surface))
                            .border_1()
                            .border_color(ThemeTokens::color(tokens.border))
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap(px(6.0))
                            .text_size(px(FONT_SM))
                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                            .text_color(ThemeTokens::color(tokens.primary))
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
                                    .size(px(14.0))
                                    .flex_shrink_0()
                                    .text_color(ThemeTokens::color(tokens.primary)),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .truncate()
                                    .text_center()
                                    .child("尚未选择连接，打开连接管理"),
                            ),
                    ),
                )
                .into_any_element();
        }

        let cid = active_conn_id.unwrap_or_default();
        let state_for_schema = self.app_state.clone();
        let schema_label = explorer_schema
            .clone()
            .unwrap_or_else(|| "默认 Schema".to_string());

        // Compute counts for Object Kind dropdown and Segmented `全部 N | 收藏 M | 最近 K`
        let kind_counts: [(ExplorerObjectKind, usize); 7] = [
            (
                ExplorerObjectKind::Tables,
                cat_ref.map_or(0, |c| c.tables.len()),
            ),
            (
                ExplorerObjectKind::Views,
                cat_ref.map_or(0, |c| c.views.len()),
            ),
            (
                ExplorerObjectKind::MaterializedViews,
                cat_ref.map_or(0, |c| c.materialized_views.len()),
            ),
            (
                ExplorerObjectKind::Sequences,
                cat_ref.map_or(0, |c| c.sequences.len()),
            ),
            (
                ExplorerObjectKind::Triggers,
                cat_ref.map_or(0, |c| c.triggers.len()),
            ),
            (
                ExplorerObjectKind::Procedures,
                cat_ref.map_or(0, |c| c.procedures.len()),
            ),
            (
                ExplorerObjectKind::Functions,
                cat_ref.map_or(0, |c| c.functions.len()),
            ),
        ];

        let table_all_count = cat_ref.map_or(0, |c| c.tables.len());
        let fav_count = fav_objects.iter().filter(|o| o.connection_id == cid).count();
        let recent_count = recent_objects
            .iter()
            .filter(|o| o.connection_id == cid)
            .count();

        let self_ent = cx.entity().clone();
        let selected_kind = self.selected_kind;

        // Exact 3-row `.explorer-filters`
        let mut filters_block = div()
            .w_full()
            .flex_shrink_0()
            .px(px(10.0))
            .pt(px(8.0))
            .pb(px(9.0))
            .border_b_1()
            .border_color(ThemeTokens::color(tokens.border_subtle))
            .flex()
            .flex_col()
            .gap(px(6.0))
            // Row 1: Full-width bordered Schema Select
            .child(
                div()
                    .w_full()
                    .h(px(30.0))
                    .rounded(px(6.0))
                    .bg(ThemeTokens::color(tokens.surface))
                    .border_1()
                    .border_color(ThemeTokens::color(tokens.border))
                    .px(px(4.0))
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .child(
                        Button::new("explorer-schema-select")
                            .ghost()
                            .xsmall()
                            .w_full()
                            .dropdown_caret(true)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        Icon::new(IconName::Database)
                                            .size(px(12.0))
                                            .text_color(ThemeTokens::color(tokens.text_secondary)),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child(schema_label),
                                    ),
                            )
                            .dropdown_menu(move |mut menu: PopupMenu, _window, _cx| {
                                menu = menu.min_w(px(210.0)).max_h(px(300.0)).scrollable(true);
                                if schemas.is_empty() {
                                    menu = menu
                                        .item(PopupMenuItem::new("暂无可用 Schema").disabled(true));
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
                            }),
                    ),
            )
            // Row 2: [112px Object Kind dropdown | flex_1 Search Input | + Create]
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .w(px(108.0))
                            .h(px(30.0))
                            .flex_shrink_0()
                            .rounded(px(6.0))
                            .bg(ThemeTokens::color(tokens.surface))
                            .border_1()
                            .border_color(ThemeTokens::color(tokens.border))
                            .px(px(4.0))
                            .flex()
                            .items_center()
                            .child(
                                Button::new("explorer-kind-select")
                                    .ghost()
                                    .xsmall()
                                    .w_full()
                                    .dropdown_caret(true)
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(5.0))
                                            .min_w_0()
                                            .child(
                                                Icon::new(selected_kind.icon())
                                                    .size(px(12.0))
                                                    .text_color(ThemeTokens::color(tokens.primary)),
                                            )
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_size(px(FONT_SM))
                                                    .text_color(ThemeTokens::color(tokens.text))
                                                    .child(selected_kind.label()),
                                            ),
                                    )
                                    .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                                        menu = menu.min_w(px(170.0));
                                        for (kind, count) in kind_counts {
                                            let ent = self_ent.clone();
                                            menu = menu.item(
                                                PopupMenuItem::new(format!(
                                                    "{} ({count})",
                                                    kind.label()
                                                ))
                                                .icon(kind.icon())
                                                .checked(selected_kind == kind)
                                                .on_click(move |_, _, cx| {
                                                    ent.update(cx, |this, cx| {
                                                        this.selected_kind = kind;
                                                        if kind != ExplorerObjectKind::Tables {
                                                            this.filter_tab = ExplorerFilterTab::All;
                                                        }
                                                        cx.notify();
                                                    });
                                                }),
                                            );
                                        }
                                        menu
                                    }),
                            ),
                    )
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&self.search_input)
                                .small()
                                .cleanable(true)
                                .prefix(
                                    Icon::new(IconName::Search)
                                        .size(px(12.0))
                                        .text_color(ThemeTokens::color(tokens.text_secondary)),
                                ),
                        ),
                    )
                    .child(
                        Button::new("explorer-new-table")
                            .ghost()
                            .small()
                            .compact()
                            .icon(IconName::Plus)
                            .tooltip("新建表")
                            .on_click(cx.listener({
                                let schema = explorer_schema.clone();
                                move |this, _, _, cx| {
                                    let sc = schema.clone();
                                    this.app_state.update(cx, |_, cx| {
                                        cx.emit(WorkbenchEvent::OpenCreateTable {
                                            connection_id: cid,
                                            schema: sc,
                                        });
                                    });
                                }
                            })),
                    ),
            );

        // Row 3 (Tables only): Segmented `全部 N | 收藏 M | 最近 K` with live counts
        if selected_kind == ExplorerObjectKind::Tables {
            let tabs_spec = [
                (ExplorerFilterTab::All, format!("全部 {table_all_count}")),
                (ExplorerFilterTab::Favorites, format!("收藏 {fav_count}")),
                (ExplorerFilterTab::Recent, format!("最近 {recent_count}")),
            ];
            filters_block = filters_block.child(
                div()
                    .w_full()
                    .p(px(2.0))
                    .rounded(px(7.0))
                    .bg(ThemeTokens::color(tokens.app_bg))
                    .border_1()
                    .border_color(ThemeTokens::color(tokens.border_subtle))
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .children(tabs_spec.into_iter().enumerate().map(|(ix, (tab_kind, label))| {
                        let active = self.filter_tab == tab_kind;
                        div()
                            .id(("explorer-seg-tab", ix))
                            .flex_1()
                            .min_w_0()
                            .py(px(3.0))
                            .rounded(px(5.0))
                            .bg(if active {
                                ThemeTokens::color(tokens.surface)
                            } else {
                                ThemeTokens::color_alpha(0x000000, 0.0)
                            })
                            .text_color(ThemeTokens::color(if active {
                                tokens.primary
                            } else {
                                tokens.text_secondary
                            }))
                            .text_size(px(FONT_XS))
                            .font_weight(if active {
                                gpui_kit::FontWeight::SEMIBOLD
                            } else {
                                gpui_kit::FontWeight::NORMAL
                            })
                            .flex()
                            .justify_center()
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.filter_tab = tab_kind;
                                    cx.notify();
                                }),
                            )
                            .child(label)
                    })),
            );
        }

        // Compute displayed items & footer count
        let (tree_body, loaded_count) = if let Some(ref cat) = catalog
            && cat.loading
        {
            (
                PanelLoading::render("正在加载元数据...", &tokens).into_any_element(),
                0usize,
            )
        } else if let Some(ref cat) = catalog
            && let Some(ref err) = cat.error
        {
            let schema = explorer_schema.clone();
            let st = self.app_state.clone();
            (
                div()
                    .flex_1()
                    .p(px(8.0))
                    .child(ErrorBanner::render(
                        "explorer-retry",
                        err.clone(),
                        Some(
                            move |_: &gpui_kit::ClickEvent,
                                  _: &mut Window,
                                  cx: &mut gpui_kit::App| {
                                st.update(cx, |_, cx| {
                                    cx.emit(WorkbenchEvent::MetadataInvalidated {
                                        connection_id: cid,
                                        schema: schema.clone(),
                                    });
                                });
                            },
                        ),
                        &tokens,
                    ))
                    .into_any_element(),
                0usize,
            )
        } else {
            let items: Vec<CatalogObjectItem> = match self.filter_tab {
                ExplorerFilterTab::Favorites if selected_kind == ExplorerObjectKind::Tables => {
                    fav_objects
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
                        .collect()
                }
                ExplorerFilterTab::Recent if selected_kind == ExplorerObjectKind::Tables => {
                    recent_objects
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
                        .collect()
                }
                _ => {
                    let cat = catalog.unwrap_or_default();
                    selected_kind
                        .items(&cat)
                        .iter()
                        .filter(|i| {
                            keyword.is_empty()
                                || i.name.to_lowercase().contains(&keyword)
                                || i.comment
                                    .as_deref()
                                    .is_some_and(|c| c.to_lowercase().contains(&keyword))
                        })
                        .cloned()
                        .collect()
                }
            };

            let count = items.len();
            let body = if items.is_empty() {
                let (icon, title) = match self.filter_tab {
                    ExplorerFilterTab::Favorites => (IconName::Star, "暂无收藏对象".to_string()),
                    ExplorerFilterTab::Recent => (IconName::Clock, "暂无最近访问".to_string()),
                    ExplorerFilterTab::All => (
                        selected_kind.icon(),
                        if keyword.is_empty() {
                            format!("当前 Schema 暂无{}对象", selected_kind.label())
                        } else {
                            "未找到匹配的数据库对象".to_string()
                        },
                    ),
                };
                div()
                    .flex_1()
                    .min_h_0()
                    .child(PanelEmpty::render(icon, title, None, &tokens))
                    .into_any_element()
            } else {
                self.render_object_list(&items, active_tab_id.as_ref(), &tokens, cx)
                    .into_any_element()
            };
            (body, count)
        };

        // 29px `.explorer-footer` inside sidebar
        let footer = div()
            .w_full()
            .h(px(29.0))
            .flex_shrink_0()
            .px(px(10.0))
            .border_t_1()
            .border_color(ThemeTokens::color(tokens.border_subtle))
            .bg(ThemeTokens::color(tokens.surface_subtle))
            .flex()
            .items_center()
            .justify_between()
            .text_size(px(FONT_XS))
            .text_color(ThemeTokens::color(tokens.text_secondary))
            .child(format!(
                "已加载 {loaded_count} 个{}对象",
                selected_kind.label()
            ))
            .child(
                explorer_schema
                    .as_deref()
                    .unwrap_or("默认")
                    .to_string(),
            );

        div()
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .bg(ThemeTokens::color(tokens.surface_subtle))
            .flex()
            .flex_col()
            .child(explorer_header)
            .child(filters_block)
            .child(tree_body)
            .child(footer)
            .into_any_element()
    }
}

impl ResourceExplorerView {
    fn render_object_list(
        &self,
        items: &[CatalogObjectItem],
        active_tab_id: Option<&DocumentTabId>,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut col = div().flex().flex_col().gap(px(2.0)).p(px(6.0));
        for (ix, item) in items.iter().enumerate() {
            col = col.child(self.render_object_row(ix, item, active_tab_id, tokens, cx));
        }
        div()
            .id("explorer-tree-scroll")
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
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let is_active = Self::is_item_active(item, active_tab_id);
        let is_fav = self.app_state.read(cx).is_favorite_object(
            item.connection_id,
            item.schema.as_deref(),
            &item.name,
        );
        let item_click = item.clone();
        let item_menu = item.clone();
        let item_struct_quick = item.clone();
        let item_fav_quick = item.clone();
        let app_state_menu = self.app_state.clone();
        let hover_bg = if is_active {
            ThemeTokens::color(tokens.primary_soft)
        } else {
            ThemeTokens::color(tokens.surface_hover)
        };
        let row_bg = if is_active {
            ThemeTokens::color(tokens.primary_soft)
        } else {
            ThemeTokens::color_alpha(0x000000, 0.0)
        };
        let icon_color = if is_active {
            tokens.primary
        } else if item.kind.is_none() {
            tokens.success
        } else {
            tokens.warning
        };

        let mut row = div()
            .id(("explorer-obj-row", ix))
            .h(px(30.0))
            .px(px(8.0))
            .rounded(px(8.0))
            .bg(row_bg)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.open_item_primary(&item_click, cx);
                }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .min_w_0()
                    .flex_1()
                    .child(
                        Icon::new(Self::item_icon(item))
                            .size(px(14.0))
                            .text_color(ThemeTokens::color(icon_color)),
                    )
                    .child(
                        div()
                            .text_size(px(FONT_SM))
                            .font_weight(if is_active {
                                gpui_kit::FontWeight::MEDIUM
                            } else {
                                gpui_kit::FontWeight::NORMAL
                            })
                            .text_color(ThemeTokens::color(if is_active {
                                tokens.primary
                            } else {
                                tokens.text
                            }))
                            .truncate()
                            .child(item.name.clone()),
                    )
                    .children(item.comment.as_ref().filter(|c| !c.is_empty()).map(|c| {
                        div()
                            .text_size(px(FONT_XS))
                            .text_color(ThemeTokens::color(tokens.text_secondary))
                            .truncate()
                            .child(c.clone())
                    })),
            );

        // Compact right-side quick actions on active or favorited rows
        let mut quick = div().flex().items_center().gap(px(2.0)).flex_shrink_0();
        if is_active && item.kind.is_none() {
            quick = quick.child(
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
                            title: item_struct_quick.name.clone(),
                            connection_id: item_struct_quick.connection_id,
                            execution_schema: item_struct_quick.schema.clone(),
                            dirty: false,
                            initial_sql: None,
                        };
                        this.app_state
                            .update(cx, |s, cx| s.open_or_activate_tab(tab, cx));
                    })),
            );
        }
        if is_fav || is_active {
            quick = quick.child(
                Button::new(("explorer-row-fav", ix))
                    .ghost()
                    .xsmall()
                    .compact()
                    .icon(IconName::Star)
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
        }
        row = row.child(quick);

        row.context_menu(move |mut menu: PopupMenu, _window, _cx| {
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
                                title: it_struct.name.clone(),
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
        })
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
