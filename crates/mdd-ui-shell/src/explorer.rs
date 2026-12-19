use crate::{
    primitives::{ErrorBanner, PanelEmpty, PanelLoading},
    state::{AppState, CatalogObjectItem, DocumentTab, DocumentTabId, WorkbenchEvent},
    theme::{FONT_SM, FONT_XS, ThemeTokens},
};
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Render, SharedString, Styled as _,
    Subscription, Window,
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
use mdd_core::SchemaObjectKind;
use mdd_store::ObjectRef;
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExplorerFilterTab {
    All,
    Favorites,
    Recent,
}

/// Collapsible left Resource Explorer with independent `explorer_schema` selector,
/// keyword search, `全部` / `收藏` / `最近` filter tabs, grouped collapsible `ObjectTree`
/// with inline comments, quick actions (`新建表`, `ER图`), and full right-click context menus.
pub struct ResourceExplorerView {
    app_state: Entity<AppState>,
    search_input: Entity<InputState>,
    filter_tab: ExplorerFilterTab,
    collapsed_groups: HashSet<&'static str>,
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
                .placeholder("搜索表、视图、对象...")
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
            filter_tab: ExplorerFilterTab::All,
            collapsed_groups: HashSet::new(),
            _subscriptions: vec![input_sub, app_obs],
        }
    }

    fn toggle_group(&mut self, key: &'static str, cx: &mut Context<Self>) {
        if !self.collapsed_groups.remove(key) {
            self.collapsed_groups.insert(key);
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

    fn group_icon(key: &str) -> IconName {
        match key {
            "tables" => IconName::Table2,
            "views" | "matviews" => IconName::Eye,
            "sequences" => IconName::Hash,
            "triggers" => IconName::Zap,
            "procedures" | "functions" => IconName::Code,
            _ => IconName::Folder,
        }
    }
}

impl Render for ResourceExplorerView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (
            tokens,
            collapsed,
            width,
            active_conn_id,
            explorer_schema,
            catalog,
            fav_objects,
            recent_objects,
        ) = {
            let state = self.app_state.read(cx);
            (
                state.tokens(),
                state.explorer_collapsed,
                state.explorer_width,
                state.active_connection_id,
                state.explorer_schema.clone(),
                state.active_catalog().cloned(),
                state.favorite_objects.clone(),
                state.recent_objects.clone(),
            )
        };

        if collapsed {
            return div().w(px(0.0)).overflow_hidden().into_any_element();
        }

        let keyword = self.search_input.read(cx).value().trim().to_lowercase();
        let schemas = catalog
            .as_ref()
            .map(|c| c.schemas.clone())
            .unwrap_or_default();

        let state_for_schema = self.app_state.clone();
        let schema_label = explorer_schema
            .clone()
            .unwrap_or_else(|| "选择 Schema".to_string());

        // Top controls: Schema picker + Refresh + Quick actions
        let top_bar = div()
            .p(px(8.0))
            .border_b_1()
            .border_color(ThemeTokens::color(tokens.border_subtle))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(4.0))
                    .child(
                        Button::new("explorer-schema-select")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Database)
                            .label(schema_label)
                            .dropdown_caret(true)
                            .dropdown_menu(move |mut menu: PopupMenu, _window, _cx| {
                                menu = menu.min_w(px(200.0)).max_h(px(300.0)).scrollable(true);
                                if schemas.is_empty() {
                                    menu =
                                        menu.item(PopupMenuItem::new("暂无可用 Schema").disabled(true));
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
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.0))
                            .child(
                                Button::new("explorer-new-table")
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
                                            }
                                        }
                                    })),
                            )
                            .child(
                                Button::new("explorer-er-diagram")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Sparkles)
                                    .tooltip("打开 ER 关系图")
                                    .on_click(cx.listener({
                                        let schema = explorer_schema.clone();
                                        move |this, _, _, cx| {
                                            if let Some(cid) = active_conn_id {
                                                let tab = DocumentTab {
                                                    id: DocumentTabId::ErDiagram {
                                                        connection_id: cid,
                                                        schema: schema.clone(),
                                                    },
                                                    title: format!(
                                                        "ER 图 ({})",
                                                        schema.as_deref().unwrap_or("默认")
                                                    ),
                                                    connection_id: cid,
                                                    execution_schema: schema.clone(),
                                                    dirty: false,
                                                    initial_sql: None,
                                                };
                                                this.app_state.update(cx, |s, cx| {
                                                    s.open_or_activate_tab(tab, cx);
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
                            ),
                    ),
            )
            .child(
                Input::new(&self.search_input)
                    .small()
                    .cleanable(true)
                    .prefix(
                        Icon::new(IconName::Search)
                            .size(px(13.0))
                            .text_color(ThemeTokens::color(tokens.text_secondary)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .children([
                        (ExplorerFilterTab::All, "全部"),
                        (ExplorerFilterTab::Favorites, "收藏"),
                        (ExplorerFilterTab::Recent, "最近"),
                    ].into_iter().map(|(tab_kind, label)| {
                        let active = self.filter_tab == tab_kind;
                        div()
                            .id(SharedString::from(format!("explorer-filter-{label}")))
                            .flex_1()
                            .py(px(3.0))
                            .rounded(ThemeTokens::radius_sm())
                            .bg(if active {
                                ThemeTokens::color(tokens.primary_soft)
                            } else {
                                ThemeTokens::color(tokens.surface_subtle)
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

        // Object tree body
        let tree_body = if active_conn_id.is_none() {
            PanelEmpty::render(
                IconName::Database,
                "未选择数据库连接",
                Some("请在顶部选择或新建连接".into()),
                &tokens,
            )
            .into_any_element()
        } else if let Some(ref cat) = catalog
            && cat.loading
        {
            PanelLoading::render("正在加载元数据...", &tokens).into_any_element()
        } else if let Some(ref cat) = catalog
            && let Some(ref err) = cat.error
        {
            let schema = explorer_schema.clone();
            let cid = active_conn_id.unwrap_or_default();
            let st = self.app_state.clone();
            div()
                .p(px(8.0))
                .child(ErrorBanner::render(
                    "explorer-retry",
                    err.clone(),
                    Some(move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut gpui_kit::App| {
                        st.update(cx, |_, cx| {
                            cx.emit(WorkbenchEvent::MetadataInvalidated {
                                connection_id: cid,
                                schema: schema.clone(),
                            });
                        });
                    }),
                    &tokens,
                ))
                .into_any_element()
        } else {
            let cid = active_conn_id.unwrap_or_default();
            match self.filter_tab {
                ExplorerFilterTab::Favorites => {
                    let filtered: Vec<CatalogObjectItem> = fav_objects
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
                    if filtered.is_empty() {
                        PanelEmpty::render(IconName::Star, "暂无收藏对象", None, &tokens)
                            .into_any_element()
                    } else {
                        self.render_flat_list("fav", &filtered, &tokens, cx)
                            .into_any_element()
                    }
                }
                ExplorerFilterTab::Recent => {
                    let filtered: Vec<CatalogObjectItem> = recent_objects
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
                    if filtered.is_empty() {
                        PanelEmpty::render(IconName::Clock, "暂无最近访问", None, &tokens)
                            .into_any_element()
                    } else {
                        self.render_flat_list("recent", &filtered, &tokens, cx)
                            .into_any_element()
                    }
                }
                ExplorerFilterTab::All => {
                    let cat = catalog.unwrap_or_default();
                    let groups: [(&'static str, &'static str, &[CatalogObjectItem]); 7] = [
                        ("tables", "表", &cat.tables),
                        ("views", "视图", &cat.views),
                        ("matviews", "物化视图", &cat.materialized_views),
                        ("sequences", "序列", &cat.sequences),
                        ("triggers", "触发器", &cat.triggers),
                        ("procedures", "存储过程", &cat.procedures),
                        ("functions", "函数", &cat.functions),
                    ];
                    let mut list = div().flex().flex_col().gap(px(2.0)).p(px(6.0));
                    let mut total_matched = 0usize;

                    for (gkey, glabel, items) in groups {
                        let matched: Vec<&CatalogObjectItem> = items
                            .iter()
                            .filter(|i| {
                                keyword.is_empty()
                                    || i.name.to_lowercase().contains(&keyword)
                                    || i.comment
                                        .as_deref()
                                        .is_some_and(|c| c.to_lowercase().contains(&keyword))
                            })
                            .collect();
                        if matched.is_empty() && !keyword.is_empty() {
                            continue;
                        }
                        total_matched += matched.len();
                        let is_collapsed = self.collapsed_groups.contains(gkey) && keyword.is_empty();
                        let chevron = if is_collapsed {
                            IconName::ChevronRight
                        } else {
                            IconName::ChevronDown
                        };
                        let hover_bg = ThemeTokens::color(tokens.surface_hover);

                        list = list.child(
                            div()
                                .id(SharedString::from(format!("obj-grp-{gkey}")))
                                .px(px(6.0))
                                .py(px(4.0))
                                .rounded(ThemeTokens::radius_sm())
                                .flex()
                                .items_center()
                                .justify_between()
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        this.toggle_group(gkey, cx);
                                    }),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(5.0))
                                        .child(
                                            Icon::new(chevron)
                                                .size(px(12.0))
                                                .text_color(ThemeTokens::color(
                                                    tokens.text_secondary,
                                                )),
                                        )
                                        .child(
                                            Icon::new(Self::group_icon(gkey))
                                                .size(px(13.0))
                                                .text_color(ThemeTokens::color(tokens.primary)),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(FONT_SM))
                                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                .text_color(ThemeTokens::color(tokens.text))
                                                .child(glabel),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(FONT_XS))
                                        .text_color(ThemeTokens::color(tokens.text_secondary))
                                        .child(format!("{}", matched.len())),
                                ),
                        );

                        if !is_collapsed {
                            for (ix, item) in matched.into_iter().enumerate() {
                                list = list.child(self.render_object_row(
                                    gkey,
                                    ix,
                                    item,
                                    &tokens,
                                    cx,
                                ));
                            }
                        }
                    }

                    if total_matched == 0 && !keyword.is_empty() {
                        PanelEmpty::render(
                            IconName::Search,
                            "未找到匹配的数据库对象",
                            None,
                            &tokens,
                        )
                        .into_any_element()
                    } else {
                        div()
                            .id("explorer-tree-scroll")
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
            .w(px(width))
            .h_full()
            .flex_shrink_0()
            .bg(ThemeTokens::color(tokens.surface))
            .border_r_1()
            .border_color(ThemeTokens::color(tokens.border))
            .flex()
            .flex_col()
            .child(top_bar)
            .child(tree_body)
            .into_any_element()
    }
}

impl ResourceExplorerView {
    fn render_flat_list(
        &self,
        prefix: &'static str,
        items: &[CatalogObjectItem],
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut col = div().flex().flex_col().gap(px(2.0)).p(px(6.0));
        for (ix, item) in items.iter().enumerate() {
            col = col.child(self.render_object_row(prefix, ix, item, tokens, cx));
        }
        div()
            .id(SharedString::from(format!("explorer-flat-{prefix}")))
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(col)
    }

    fn render_object_row(
        &self,
        group_key: &'static str,
        ix: usize,
        item: &CatalogObjectItem,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let is_fav = self.app_state.read(cx).is_favorite_object(
            item.connection_id,
            item.schema.as_deref(),
            &item.name,
        );
        let item_click = item.clone();
        let item_menu = item.clone();
        let app_state_menu = self.app_state.clone();
        let hover_bg = ThemeTokens::color(tokens.surface_hover);

        let mut row = div()
            .id((group_key, ix))
            .pl(px(22.0))
            .pr(px(8.0))
            .py(px(4.0))
            .rounded(ThemeTokens::radius_sm())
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
                    .gap(px(6.0))
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .text_size(px(FONT_SM))
                            .text_color(ThemeTokens::color(tokens.text))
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

        if is_fav {
            row = row.child(
                Icon::new(IconName::Star)
                    .size(px(11.0))
                    .text_color(ThemeTokens::color(tokens.warning)),
            );
        }

        row.context_menu(move |menu: PopupMenu, _window, _cx| {
            let it_data = item_menu.clone();
            let it_struct = item_menu.clone();
            let it_ddl = item_menu.clone();
            let it_life = item_menu.clone();
            let it_copy = item_menu.clone();
            let it_er = item_menu.clone();
            let it_search = item_menu.clone();
            let it_fav = item_menu.clone();

            let st1 = app_state_menu.clone();
            let st2 = app_state_menu.clone();
            let st3 = app_state_menu.clone();
            let st4 = app_state_menu.clone();
            let st5 = app_state_menu.clone();
            let st6 = app_state_menu.clone();
            let st7 = app_state_menu.clone();

            menu.item(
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
                        st1.update(cx, |s, cx| s.open_or_activate_tab(tab, cx));
                    }),
            )
            .item(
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
                        st2.update(cx, |s, cx| s.open_or_activate_tab(tab, cx));
                    }),
            )
            .item(
                PopupMenuItem::new("生成 DDL")
                    .icon(IconName::FileCode)
                    .on_click(move |_, _, cx| {
                        st3.update(cx, |_, cx| {
                            cx.emit(WorkbenchEvent::GenerateDdl {
                                connection_id: it_ddl.connection_id,
                                schema: it_ddl.schema.clone(),
                                object_name: it_ddl.name.clone(),
                                object_type: it_ddl.object_type.clone(),
                            });
                        });
                    }),
            )
            .item(
                PopupMenuItem::new("表管理")
                    .icon(IconName::Settings)
                    .on_click(move |_, _, cx| {
                        st4.update(cx, |_, cx| {
                            cx.emit(WorkbenchEvent::OpenTableLifecycle {
                                connection_id: it_life.connection_id,
                                schema: it_life.schema.clone(),
                                table: it_life.name.clone(),
                            });
                        });
                    }),
            )
            .separator()
            .item(
                PopupMenuItem::new("复制名称")
                    .icon(IconName::Copy)
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(it_copy.name.clone()));
                    }),
            )
            .item(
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
                        st5.update(cx, |s, cx| s.open_or_activate_tab(tab, cx));
                    }),
            )
            .item(
                PopupMenuItem::new("数据检索")
                    .icon(IconName::Search)
                    .on_click(move |_, _, cx| {
                        st6.update(cx, |_, cx| {
                            cx.emit(WorkbenchEvent::OpenDataSearch {
                                connection_id: it_search.connection_id,
                                schema: it_search.schema.clone(),
                                table: Some(it_search.name.clone()),
                            });
                        });
                    }),
            )
            .separator()
            .item(
                PopupMenuItem::new(if is_fav { "取消收藏" } else { "加入收藏" })
                    .icon(IconName::Star)
                    .on_click(move |_, _, cx| {
                        let obj = ObjectRef {
                            connection_id: it_fav.connection_id,
                            schema_name: it_fav.schema.clone(),
                            object_name: it_fav.name.clone(),
                            object_type: it_fav.object_type.clone(),
                        };
                        st7.update(cx, |s, cx| s.toggle_favorite_object(obj, cx));
                    }),
            )
        })
    }
}

fn object_type_to_kind(object_type: &str) -> Option<SchemaObjectKind> {
    match object_type.trim().to_ascii_uppercase().as_str() {
        "VIEW" => Some(SchemaObjectKind::View),
        "MATERIALIZED_VIEW" | "MATERIALIZED VIEW" => Some(SchemaObjectKind::MaterializedView),
        "SEQUENCE" => Some(SchemaObjectKind::Sequence),
        "TRIGGER" => Some(SchemaObjectKind::Trigger),
        "PROCEDURE" => Some(SchemaObjectKind::Procedure),
        "FUNCTION" => Some(SchemaObjectKind::Function),
        _ => None,
    }
}
