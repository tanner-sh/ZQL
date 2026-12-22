use crate::{
    lifecycle::{TableLifecycleEvent, TableLifecycleMode, TableLifecyclePanel},
    runtime::{ensure_production_confirmation, run_on_tokio, update_weak},
    style::{
        accent_sub_tab_pill, action_bar, form_row, group_header, labeled_field, metadata_row,
        sub_toolbar, table_head_strip, workspace_toolbar,
    },
    table_designer::{TableDefinitionEditor, TableDesignerEvent},
};
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Render, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Disableable as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Editor, EditorState, Input, InputState},
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
        scroll::ScrollableElement as _,
    },
    div, px,
};
use zql_core::{
    DbType, ForeignKeyInfo, ObjectDetail, StatusKind, WorkspaceStatus,
};
use zql_engine::{
    EngineHub, MySqlTableProperties, MySqlTablePropertiesChange, OracleTableStorage,
};
use zql_ui_shell::{
    AppState, DocumentTab, DocumentTabId, ErrorBanner, FONT_MD, FONT_SM, FONT_XS, HeaderDockAction,
    HeaderDockState, ICON_SM, PanelEmpty, PanelLoading, SPACE_LG, SPACE_MD, SPACE_SM,
    SPACE_XL, SPACE_XS, ThemeTokens, WIDE_DOCK_BREAKPOINT, WorkbenchEvent, active_mono_font,
    db_type_badge, hairline_v, inline_feedback_banner, key_badge, object_type_badge, pill_badge,
    tinted_badge, type_chip,
};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectDetailTab {
    Columns,
    Indexes,
    OracleStorage,
    MySqlProperties,
    Relations,
    Ddl,
    Designer,
}

impl ObjectDetailTab {
    pub fn label(self, designer_dirty: bool) -> String {
        match self {
            Self::Columns => "列".into(),
            Self::Indexes => "索引".into(),
            Self::OracleStorage => "存储与分区".into(),
            Self::MySqlProperties => "表属性".into(),
            Self::Relations => "外键关系".into(),
            Self::Ddl => "DDL".into(),
            Self::Designer => {
                if designer_dirty {
                    "表设计器 *".into()
                } else {
                    "表设计器".into()
                }
            }
        }
    }

    pub fn label_with_counts(
        self,
        col_count: Option<usize>,
        idx_count: Option<usize>,
        rel_count: Option<usize>,
        designer_dirty: bool,
    ) -> String {
        match self {
            Self::Columns => match col_count {
                Some(n) => format!("字段 ({n})"),
                None => "字段".into(),
            },
            Self::Indexes => match idx_count {
                Some(n) => format!("索引 ({n})"),
                None => "索引".into(),
            },
            Self::Relations => match rel_count {
                Some(n) => format!("外键关系 ({n})"),
                None => "外键关系".into(),
            },
            other => other.label(designer_dirty),
        }
    }
}

/// Compute visible tabs for a given dialect.
pub fn visible_detail_tabs(db_type: DbType) -> Vec<ObjectDetailTab> {
    let mut tabs = vec![ObjectDetailTab::Columns, ObjectDetailTab::Indexes];
    if db_type.is_oracle_family() {
        tabs.push(ObjectDetailTab::OracleStorage);
    }
    if db_type.is_mysql_compatible() {
        tabs.push(ObjectDetailTab::MySqlProperties);
    }
    tabs.push(ObjectDetailTab::Relations);
    tabs.push(ObjectDetailTab::Ddl);
    tabs.push(ObjectDetailTab::Designer);
    tabs
}

struct MySqlPropsForm {
    engine: Entity<InputState>,
    charset: Entity<InputState>,
    collation: Entity<InputState>,
    auto_increment: Entity<InputState>,
    table_comment: Entity<InputState>,
    preview_editor: Option<Entity<EditorState>>,
    busy: bool,
    error: Option<String>,
}

/// Object Detail Workspace with 7 ZQL tabs: Columns, Indexes, Oracle Storage,
/// MySQL Table Properties, Inbound/Outbound FK Relations, Syntax-highlighted DDL,
/// and Visual Table Designer (with dirty `*` marker) + Table Lifecycle drawer.
pub struct ObjectDetailWorkspaceView {
    engine: Arc<EngineHub>,
    app_state: Entity<AppState>,
    connection_id: i64,
    schema_name: Option<String>,
    object_name: String,

    active_tab: ObjectDetailTab,
    loading: bool,
    error: Option<String>,

    detail: Option<ObjectDetail>,
    incoming_fks: Vec<ForeignKeyInfo>,
    ddl_text: String,
    ddl_editor: Option<Entity<EditorState>>,
    oracle_storage: Option<OracleTableStorage>,
    mysql_props: Option<MySqlPropsForm>,

    designer: Option<Entity<TableDefinitionEditor>>,
    designer_dirty: bool,
    lifecycle_panel: Option<Entity<TableLifecyclePanel>>,

    _subs: Vec<Subscription>,
}

pub type ObjectDetailView = ObjectDetailWorkspaceView;

impl ObjectDetailWorkspaceView {
    pub fn new(
        engine: Arc<EngineHub>,
        app_state: Entity<AppState>,
        connection_id: i64,
        schema_name: Option<String>,
        object_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let sub_app_state = cx.observe(&app_state, |_, _, cx| cx.notify());
        let sub_events = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| match ev {
                WorkbenchEvent::ActivateTab(id) if this.matches_tab_id(id) => {
                    this.sync_header_dock(cx);
                }
                WorkbenchEvent::HeaderDockActionClicked(action_id) if this.is_active_tab(cx) => {
                    match action_id.as_str() {
                        "obj.open_data" => {
                            let sc = this.schema_name.clone();
                            let name = this.object_name.clone();
                            this.open_table_data(sc, name, cx);
                        }
                        "obj.script" => this.open_ddl_in_sql(cx),
                        "obj.rename" => this.open_lifecycle(TableLifecycleMode::Rename, window, cx),
                        "obj.drop" => this.open_lifecycle(TableLifecycleMode::Drop, window, cx),
                        "obj.refresh" => this.reload(window, cx),
                        _ => {}
                    }
                }
                _ => {}
            },
        );
        let mut view = Self {
            engine,
            app_state,
            connection_id,
            schema_name,
            object_name,
            active_tab: ObjectDetailTab::Columns,
            loading: false,
            error: None,
            detail: None,
            incoming_fks: Vec::new(),
            ddl_text: String::new(),
            ddl_editor: None,
            oracle_storage: None,
            mysql_props: None,
            designer: None,
            designer_dirty: false,
            lifecycle_panel: None,
            _subs: vec![sub_app_state, sub_events],
        };
        view.sync_header_dock(cx);
        view.reload(window, cx);
        view
    }

    fn matches_tab_id(&self, id: &DocumentTabId) -> bool {
        matches!(
            id,
            DocumentTabId::ObjectDetail {
                connection_id,
                schema,
                name,
                ..
            } if *connection_id == self.connection_id
                && *schema == self.schema_name
                && *name == self.object_name
        )
    }

    fn is_active_tab(&self, cx: &Context<Self>) -> bool {
        self.app_state
            .read(cx)
            .active_tab_id
            .as_ref()
            .is_some_and(|id| self.matches_tab_id(id))
    }

    fn sync_header_dock(&self, cx: &mut Context<Self>) {
        if !self.is_active_tab(cx) {
            return;
        }
        // Single-primary rule: Designer and MySqlProperties have their own primary Save/Execute button.
        let open_data_is_primary = !matches!(
            self.active_tab,
            ObjectDetailTab::Designer | ObjectDetailTab::MySqlProperties
        );
        let actions = vec![
            HeaderDockAction {
                id: "obj.open_data".into(),
                label: "打开数据".into(),
                shortcut: None,
                primary: open_data_is_primary,
                danger: false,
                disabled: false,
            },
            HeaderDockAction {
                id: "obj.script".into(),
                label: "SQL 打开 DDL".into(),
                shortcut: None,
                primary: false,
                danger: false,
                disabled: self.ddl_text.is_empty(),
            },
            HeaderDockAction {
                id: "obj.rename".into(),
                label: "重命名".into(),
                shortcut: None,
                primary: false,
                danger: false,
                disabled: false,
            },
            HeaderDockAction {
                id: "obj.refresh".into(),
                label: "刷新".into(),
                shortcut: None,
                primary: false,
                danger: false,
                disabled: self.loading,
            },
        ];
        self.app_state.update(cx, |s, cx| {
            s.set_header_dock(
                HeaderDockState {
                    actions,
                    badge_text: None,
                },
                cx,
            );
        });
    }

    fn db_type(&self, cx: &Context<Self>) -> DbType {
        self.app_state
            .read(cx)
            .connection_by_id(self.connection_id)
            .map(|c| c.db_type)
            .unwrap_or(DbType::Sqlite)
    }

    fn tab_id(&self) -> DocumentTabId {
        DocumentTabId::ObjectDetail {
            connection_id: self.connection_id,
            schema: self.schema_name.clone(),
            name: self.object_name.clone(),
            object_type: "TABLE".into(),
        }
    }

    fn sync_tab_dirty(&self, dirty: bool, cx: &mut Context<Self>) {
        let id = self.tab_id();
        self.app_state.update(cx, |s, cx| s.set_tab_dirty(&id, dirty, cx));
    }

    pub fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.loading = true;
        self.error = None;
        self.sync_header_dock(cx);
        cx.notify();

        let engine = self.engine.clone();
        let conn_id = self.connection_id;
        let schema = self.schema_name.clone();
        let name = self.object_name.clone();
        let db_type = self.db_type(cx);
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let res = run_on_tokio(async move {
                let detail = engine
                    .metadata
                    .object_detail(conn_id, schema.as_deref(), &name)
                    .await?;
                let ddl = engine
                    .metadata
                    .object_ddl(conn_id, schema.as_deref(), &name)
                    .await
                    .unwrap_or_default();

                // Populate inbound foreign keys from schema diagram if not directly provided
                let incoming_fks = if !detail.incoming_foreign_keys.is_empty() {
                    detail.incoming_foreign_keys.clone()
                } else {
                    engine
                        .metadata
                        .schema_diagram(conn_id, schema.as_deref())
                        .await
                        .map(|diag| {
                            diag.relations
                                .into_iter()
                                .filter(|r| r.to_table.eq_ignore_ascii_case(&name))
                                .map(|r| ForeignKeyInfo {
                                    name: r.constraint_name,
                                    column: r.to_column,
                                    referenced_schema: schema.clone(),
                                    referenced_table: r.from_table,
                                    referenced_column: r.from_column,
                                })
                                .collect()
                        })
                        .unwrap_or_default()
                };

                let oracle_storage = if db_type.is_oracle_family() {
                    engine
                        .metadata
                        .inspect_oracle_table_storage(conn_id, schema.as_deref(), &name)
                        .await
                        .ok()
                } else {
                    None
                };

                let mysql_props = if db_type.is_mysql_compatible() {
                    engine
                        .metadata
                        .inspect_mysql_table_properties(conn_id, schema.as_deref(), &name)
                        .await
                        .ok()
                } else {
                    None
                };

                Ok::<_, zql_core::ZqlError>((detail, ddl, incoming_fks, oracle_storage, mysql_props))
            })
            .await;

            update_weak(&weak, cx, |this, window, cx| {
                this.loading = false;
                match res {
                    Ok((detail, ddl, incoming_fks, oracle_storage, mysql_props)) => {
                        this.ddl_text = ddl.clone();
                        this.ddl_editor = Some(cx.new(|cx| {
                            zql_ui_shell::configure_sql_editor(
                                EditorState::new(window, cx),
                                Some(db_type),
                            )
                            .line_number(true)
                            .soft_wrap(false)
                            .default_value(ddl)
                        }));
                        this.incoming_fks = incoming_fks;
                        this.oracle_storage = oracle_storage;

                        if let Some(props) = mysql_props {
                            this.init_mysql_props_form(props, window, cx);
                        } else if db_type.is_mysql_compatible() && this.mysql_props.is_none() {
                            this.init_mysql_props_form(
                                MySqlTableProperties {
                                    engine: None,
                                    charset: None,
                                    collation: None,
                                    auto_increment: None,
                                    table_comment: None,
                                },
                                window,
                                cx,
                            );
                        }

                        if let Some(ref designer) = this.designer {
                            designer.update(cx, |d, cx| {
                                d.reload_from_detail(db_type, &detail, window, cx);
                            });
                        } else {
                            let designer = cx.new(|cx| {
                                TableDefinitionEditor::new(
                                    this.engine.clone(),
                                    this.app_state.clone(),
                                    this.connection_id,
                                    db_type,
                                    &detail,
                                    window,
                                    cx,
                                )
                            });
                            let sub = cx.subscribe_in(
                                &designer,
                                window,
                                |this, _, ev: &TableDesignerEvent, window, cx| match ev {
                                    TableDesignerEvent::DirtyChanged(dirty) => {
                                        this.designer_dirty = *dirty;
                                        this.sync_tab_dirty(*dirty, cx);
                                        cx.notify();
                                    }
                                    TableDesignerEvent::DesignExecuted
                                    | TableDesignerEvent::ReloadRequested => {
                                        this.reload(window, cx);
                                    }
                                },
                            );
                            this._subs.push(sub);
                            this.designer = Some(designer);
                        }

                        this.detail = Some(detail);
                    }
                    Err(err) => {
                        this.error = Some(err.message);
                    }
                }
                this.sync_header_dock(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn init_mysql_props_form(
        &mut self,
        props: MySqlTableProperties,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let engine = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("例如 InnoDB")
                .default_value(props.engine.unwrap_or_default())
        });
        let charset = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("例如 utf8mb4")
                .default_value(props.charset.unwrap_or_default())
        });
        let collation = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("例如 utf8mb4_unicode_ci")
                .default_value(props.collation.unwrap_or_default())
        });
        let auto_increment = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("自增起始值")
                .default_value(
                    props
                        .auto_increment
                        .map(|n| n.to_string())
                        .unwrap_or_default(),
                )
        });
        let table_comment = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("表注释...")
                .default_value(props.table_comment.unwrap_or_default())
        });
        self.mysql_props = Some(MySqlPropsForm {
            engine,
            charset,
            collation,
            auto_increment,
            table_comment,
            preview_editor: None,
            busy: false,
            error: None,
        });
    }

    fn build_mysql_props_change(&self, cx: &Context<Self>) -> Option<MySqlTablePropertiesChange> {
        let form = self.mysql_props.as_ref()?;
        let opt_str = |e: &Entity<InputState>| {
            let v = e.read(cx).value().trim().to_string();
            if v.is_empty() { None } else { Some(v) }
        };
        let auto_increment = form
            .auto_increment
            .read(cx)
            .value()
            .trim()
            .parse::<i64>()
            .ok();
        let comment = form.table_comment.read(cx).value().to_string();
        Some(MySqlTablePropertiesChange {
            schema_name: self.schema_name.clone(),
            table_name: self.object_name.clone(),
            engine: opt_str(&form.engine),
            charset: opt_str(&form.charset),
            collation: opt_str(&form.collation),
            auto_increment,
            table_comment: Some(comment),
            production_confirmation: None,
        })
    }

    fn preview_mysql_props(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(change) = self.build_mysql_props_change(cx) else {
            return;
        };
        match self
            .engine
            .design
            .preview_mysql_properties(self.connection_id, &change)
        {
            Ok(resp) => {
                let sql = if resp.statements.is_empty() {
                    "-- 无属性变更".to_string()
                } else {
                    resp.statements.join(";\n") + ";"
                };
                let db_type = self
                    .app_state
                    .read(cx)
                    .connection_by_id(self.connection_id)
                    .map(|c| c.db_type);
                if let Some(ref mut form) = self.mysql_props {
                    form.error = None;
                    form.preview_editor = Some(cx.new(|cx| {
                        zql_ui_shell::configure_sql_editor(EditorState::new(window, cx), db_type)
                            .line_number(true)
                            .default_value(sql)
                    }));
                }
            }
            Err(err) => {
                if let Some(ref mut form) = self.mysql_props {
                    form.error = Some(err.message);
                }
            }
        }
        cx.notify();
    }

    fn execute_mysql_props(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut change) = self.build_mysql_props_change(cx) else {
            return;
        };
        if let Some(ref mut form) = self.mysql_props {
            form.busy = true;
            form.error = None;
        }
        cx.notify();

        let profile = self
            .app_state
            .read(cx)
            .connection_by_id(self.connection_id)
            .cloned();
        let engine = self.engine.clone();
        let app_state = self.app_state.clone();
        let conn_id = self.connection_id;
        let table = self.object_name.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let prod_confirm = match ensure_production_confirmation(
                app_state,
                profile,
                format!("修改 MySQL 表属性 ({table})"),
                None,
                cx,
            )
            .await
            {
                Ok(c) => c,
                Err(_) => {
                    update_weak(&weak, cx, |this, _, cx| {
                        if let Some(ref mut f) = this.mysql_props {
                            f.busy = false;
                        }
                        cx.notify();
                    });
                    return;
                }
            };
            change.production_confirmation = prod_confirm;

            let res = run_on_tokio(async move {
                engine
                    .design
                    .execute_mysql_properties(conn_id, &change, "desktop")
                    .await
            })
            .await;

            update_weak(&weak, cx, |this, window, cx| {
                if let Some(ref mut f) = this.mysql_props {
                    f.busy = false;
                }
                match res {
                    Ok(_) => {
                        this.app_state.update(cx, |s, cx| {
                            s.set_status(
                                WorkspaceStatus {
                                    kind: StatusKind::Success,
                                    text: format!("已更新表属性：{table}"),
                                    detail: None,
                                },
                                cx,
                            );
                        });
                        this.reload(window, cx);
                    }
                    Err(err) => {
                        if let Some(ref mut f) = this.mysql_props {
                            f.error = Some(err.message);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_lifecycle(
        &mut self,
        mode: TableLifecycleMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ref panel) = self.lifecycle_panel {
            let name = self.object_name.clone();
            panel.update(cx, |p, cx| p.open_mode(mode, name, window, cx));
        } else {
            let panel = cx.new(|cx| {
                TableLifecyclePanel::new(
                    self.engine.clone(),
                    self.app_state.clone(),
                    self.connection_id,
                    self.schema_name.clone(),
                    self.object_name.clone(),
                    mode,
                    window,
                    cx,
                )
            });
            let sub = cx.subscribe_in(
                &panel,
                window,
                |this, _, ev: &TableLifecycleEvent, window, cx| match ev {
                    TableLifecycleEvent::Completed { mode, table_name } => {
                        if *mode == TableLifecycleMode::Rename {
                            this.object_name = table_name.clone();
                            this.reload(window, cx);
                        } else if *mode == TableLifecycleMode::Drop {
                            let id = this.tab_id();
                            this.app_state.update(cx, |s, cx| s.close_tab(&id, cx));
                        }
                    }
                    TableLifecycleEvent::Closed => {
                        cx.notify();
                    }
                },
            );
            self._subs.push(sub);
            self.lifecycle_panel = Some(panel);
        }
        cx.notify();
    }

    fn open_table_data(&self, schema: Option<String>, table: String, cx: &mut Context<Self>) {
        let sc = schema.or_else(|| self.schema_name.clone());
        let tab = DocumentTab {
            id: DocumentTabId::TableData {
                connection_id: self.connection_id,
                schema: sc.clone(),
                table: table.clone(),
            },
            title: table,
            connection_id: self.connection_id,
            execution_schema: sc,
            dirty: false,
            initial_sql: None,
        };
        self.app_state.update(cx, |s, cx| s.open_or_activate_tab(tab, cx));
    }

    fn open_table_detail(&self, schema: Option<String>, table: String, cx: &mut Context<Self>) {
        let sc = schema.or_else(|| self.schema_name.clone());
        let tab = DocumentTab {
            id: DocumentTabId::ObjectDetail {
                connection_id: self.connection_id,
                schema: sc.clone(),
                name: table.clone(),
                object_type: "TABLE".into(),
            },
            title: format!("{table}（结构）"),
            connection_id: self.connection_id,
            execution_schema: sc,
            dirty: false,
            initial_sql: None,
        };
        self.app_state.update(cx, |s, cx| s.open_or_activate_tab(tab, cx));
    }

    fn open_ddl_in_sql(&self, cx: &mut Context<Self>) {
        let sql = self.ddl_text.clone();
        let conn_id = self.connection_id;
        let schema = self.schema_name.clone();
        let title = format!("{} DDL", self.object_name);
        self.app_state.update(cx, |s, cx| {
            s.open_new_sql_tab(conn_id, schema.clone(), Some(title.clone()), Some(sql.clone()), cx);
            cx.emit(WorkbenchEvent::OpenSqlWithScript {
                connection_id: conn_id,
                schema,
                title,
                sql,
            });
        });
    }

    fn render_columns_tab(&self, detail: &ObjectDetail, tokens: &ThemeTokens) -> impl IntoElement {
        let rows = detail.columns.iter().map(|c| {
            let size_text = match (c.column_size, c.decimal_digits) {
                (Some(s), Some(d)) if d > 0 => format!("{s},{d}"),
                (Some(s), _) => format!("{s}"),
                _ => "-".into(),
            };
            let is_fk = detail
                .foreign_keys
                .iter()
                .any(|fk| fk.column.eq_ignore_ascii_case(&c.name));
            metadata_row(tokens)
                .child(
                    div()
                        .w(px(210.0))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_XS))
                        .overflow_hidden()
                        .child(
                            div()
                                .min_w_0()
                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                                .text_color(ThemeTokens::color(tokens.text))
                                .truncate()
                                .child(c.name.clone()),
                        )
                        .when(c.primary_key, |d| d.child(key_badge("PK", tokens)))
                        .when(is_fk, |d| d.child(key_badge("FK", tokens)))
                        .when(c.auto_increment, |d| d.child(key_badge("AI", tokens))),
                )
                .child(
                    div()
                        .w(px(140.0))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .overflow_hidden()
                        .child(type_chip(c.type_name.clone(), tokens)),
                )
                .child(
                    div()
                        .w(px(72.0))
                        .flex_shrink_0()
                        .font_family(active_mono_font())
                        .text_size(px(FONT_SM))
                        .text_color(ThemeTokens::color(tokens.text_secondary))
                        .child(size_text),
                )
                .child(
                    div()
                        .w(px(72.0))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .child(if c.nullable {
                            div()
                                .text_size(px(FONT_SM))
                                .text_color(ThemeTokens::color(tokens.text_muted))
                                .child("NULL")
                                .into_any_element()
                        } else {
                            key_badge("NN", tokens).into_any_element()
                        }),
                )
                .child(
                    div()
                        .w(px(130.0))
                        .flex_shrink_0()
                        .font_family(active_mono_font())
                        .text_size(px(FONT_SM))
                        .text_color(ThemeTokens::color(if c.default_value.is_some() {
                            tokens.code_string
                        } else {
                            tokens.text_muted
                        }))
                        .truncate()
                        .child(c.default_value.clone().unwrap_or_else(|| "-".into())),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(FONT_SM))
                        .text_color(ThemeTokens::color(tokens.text_secondary))
                        .truncate()
                        .child(c.remarks.clone().unwrap_or_default()),
                )
        });

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                table_head_strip(tokens)
                    .child(div().w(px(210.0)).flex_shrink_0().child("列名"))
                    .child(div().w(px(140.0)).flex_shrink_0().child("数据类型"))
                    .child(div().w(px(72.0)).flex_shrink_0().child("长度/精度"))
                    .child(div().w(px(72.0)).flex_shrink_0().child("约束"))
                    .child(div().w(px(130.0)).flex_shrink_0().child("默认值"))
                    .child(div().flex_1().min_w_0().child("注释")),
            )
            .child(
                div()
                    .id("od-cols-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(div().flex().flex_col().children(rows)),
            )
    }

    fn render_indexes_tab(&self, detail: &ObjectDetail, tokens: &ThemeTokens) -> impl IntoElement {
        if detail.indexes.is_empty() {
            return PanelEmpty::render(IconName::Key, "该表暂无索引定义", None, tokens)
                .into_any_element();
        }
        let rows = detail.indexes.iter().map(|idx| {
            metadata_row(tokens)
                .child(
                    div()
                        .w(px(230.0))
                        .flex_shrink_0()
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .text_color(ThemeTokens::color(tokens.text))
                        .truncate()
                        .child(idx.name.clone()),
                )
                .child(
                    div()
                        .w(px(110.0))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_XS))
                        .when(idx.primary_key_backing, |d| {
                            d.child(tinted_badge("PRIMARY", tokens.warning, tokens))
                        })
                        .when(idx.unique && !idx.primary_key_backing, |d| {
                            d.child(tinted_badge("UNIQUE", tokens.object_routine, tokens))
                        })
                        .when(!idx.unique && !idx.primary_key_backing, |d| {
                            d.child(pill_badge(
                                "NORMAL",
                                tokens.text_secondary,
                                tokens.surface_inset,
                            ))
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(active_mono_font())
                        .text_size(px(FONT_SM))
                        .text_color(ThemeTokens::color(tokens.text))
                        .child(idx.columns.join(", ")),
                )
                .child(
                    div()
                        .w(px(100.0))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .child(pill_badge(
                            idx.index_type.clone().unwrap_or_else(|| "BTREE".into()),
                            tokens.text_secondary,
                            tokens.surface_inset,
                        )),
                )
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                table_head_strip(tokens)
                    .child(div().w(px(230.0)).flex_shrink_0().child("索引名"))
                    .child(div().w(px(110.0)).flex_shrink_0().child("类型"))
                    .child(div().flex_1().min_w_0().child("包含列"))
                    .child(div().w(px(100.0)).flex_shrink_0().child("方法")),
            )
            .child(
                div()
                    .id("od-idx-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(div().flex().flex_col().children(rows)),
            )
            .into_any_element()
    }

    fn render_oracle_storage_tab(&self, tokens: &ThemeTokens) -> impl IntoElement {
        let Some(ref st) = self.oracle_storage else {
            return PanelEmpty::render(
                IconName::Database,
                "未获取到 Oracle 存储与分区信息",
                Some("请确认当前账号具备查询 ALL_TABLES / USER_TABLES 权限。".into()),
                tokens,
            )
            .into_any_element();
        };
        let mut kv: Vec<(&'static str, String)> = vec![
            (
                "表空间 (TABLESPACE)",
                st.tablespace_name.clone().unwrap_or_else(|| "-".into()),
            ),
            (
                "是否分区表 (PARTITIONED)",
                if st.partitioned { "是 (YES)" } else { "否 (NO)" }.into(),
            ),
            (
                "是否临时表 (TEMPORARY)",
                if st.temporary { "是 (YES)" } else { "否 (NO)" }.into(),
            ),
            (
                "压缩模式 (COMPRESSION)",
                st.compression.clone().unwrap_or_else(|| "-".into()),
            ),
            (
                "空闲保留百分比 (PCT_FREE)",
                st.pct_free
                    .map(|n| format!("{n}%"))
                    .unwrap_or_else(|| "-".into()),
            ),
            (
                "初始区大小 (INITIAL_EXTENT)",
                st.initial_extent
                    .map(format_oracle_bytes)
                    .unwrap_or_else(|| "-".into()),
            ),
            (
                "下一区大小 (NEXT_EXTENT)",
                st.next_extent
                    .map(format_oracle_bytes)
                    .unwrap_or_else(|| "-".into()),
            ),
            (
                "统计估算行数 (NUM_ROWS)",
                st.num_rows
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| "-".into()),
            ),
            (
                "数据块数 (BLOCKS)",
                st.blocks
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| "-".into()),
            ),
        ];
        if let Some(ref owner) = st.owner {
            kv.insert(0, ("所有者 (OWNER)", owner.clone()));
        }
        if st.partitioned
            || st.partitioning_type.is_some()
            || st.subpartitioning_type.is_some()
            || st.partition_count.is_some()
        {
            kv.push((
                "分区类型 (PARTITIONING_TYPE)",
                st.partitioning_type.clone().unwrap_or_else(|| "-".into()),
            ));
            if let Some(ref sub) = st.subpartitioning_type
                && !sub.eq_ignore_ascii_case("NONE")
            {
                kv.push(("子分区类型 (SUBPARTITIONING_TYPE)", sub.clone()));
            }
            kv.push((
                "分区数量 (PARTITION_COUNT)",
                st.partition_count
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| st.partitions.len().to_string()),
            ));
        }

        let partition_rows = st.partitions.iter().enumerate().map(|(i, p)| {
            div()
                .w_full()
                .min_h(px(26.0))
                .px(px(SPACE_LG))
                .py(px(SPACE_SM))
                .bg(ThemeTokens::color(tokens.surface))
                .border_b_1()
                .border_color(ThemeTokens::color(tokens.border_subtle))
                .flex()
                .items_center()
                .gap(px(SPACE_MD))
                .text_size(px(FONT_SM))
                .child(
                    div()
                        .w(px(36.0))
                        .flex_shrink_0()
                        .text_color(ThemeTokens::color(tokens.text_muted))
                        .child(
                            p.partition_position
                                .map(|n| n.to_string())
                                .unwrap_or_else(|| (i + 1).to_string()),
                        ),
                )
                .child(
                    div()
                        .w(px(160.0))
                        .flex_shrink_0()
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .text_color(ThemeTokens::color(tokens.text))
                        .truncate()
                        .child(p.partition_name.clone()),
                )
                .child(
                    div()
                        .w(px(120.0))
                        .flex_shrink_0()
                        .text_color(ThemeTokens::color(tokens.text_secondary))
                        .truncate()
                        .child(p.tablespace_name.clone().unwrap_or_else(|| "-".into())),
                )
                .child(
                    div()
                        .w(px(84.0))
                        .flex_shrink_0()
                        .text_color(ThemeTokens::color(tokens.text_secondary))
                        .truncate()
                        .child(p.compression.clone().unwrap_or_else(|| "-".into())),
                )
                .child(
                    div()
                        .w(px(84.0))
                        .flex_shrink_0()
                        .text_color(ThemeTokens::color(tokens.text_secondary))
                        .child(
                            p.num_rows
                                .map(|n| n.to_string())
                                .unwrap_or_else(|| "-".into()),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(ThemeTokens::color(tokens.code_type))
                        .truncate()
                        .child(p.high_value.clone().unwrap_or_else(|| "-".into())),
                )
        });

        let metrics_strip = div()
            .w_full()
            .p(px(SPACE_MD))
            .rounded(ThemeTokens::radius_lg())
            .bg(ThemeTokens::color(tokens.surface_subtle))
            .border_1()
            .border_color(ThemeTokens::color(tokens.border))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(SPACE_XL))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .child(tinted_badge("TABLESPACE", tokens.object_table, tokens))
                    .child(
                        div()
                            .font_family(active_mono_font())
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_size(px(FONT_MD))
                            .text_color(ThemeTokens::color(tokens.text))
                            .child(st.tablespace_name.clone().unwrap_or_else(|| "-".into())),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .child(tinted_badge("NUM_ROWS", tokens.code_number, tokens))
                    .child(
                        div()
                            .font_family(active_mono_font())
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_size(px(FONT_MD))
                            .text_color(ThemeTokens::color(tokens.code_number))
                            .child(
                                st.num_rows
                                    .map(|n| n.to_string())
                                    .unwrap_or_else(|| "-".into()),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .child(tinted_badge(
                        if st.partitioned { "PARTITIONED" } else { "NON-PART" },
                        if st.partitioned {
                            tokens.object_matview
                        } else {
                            tokens.text_muted
                        },
                        tokens,
                    ))
                    .child(
                        div()
                            .font_family(active_mono_font())
                            .text_size(px(FONT_SM))
                            .text_color(ThemeTokens::color(tokens.text_secondary))
                            .child(format!("{} 分区", st.partitions.len())),
                    ),
            );

        div()
            .id("od-oracle-storage-scroll")
            .size_full()
            .min_h_0()
            .overflow_y_scrollbar()
            .p(px(SPACE_XL))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_XL))
                    .child(metrics_strip)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .pb(px(SPACE_SM))
                                    .border_b_1()
                                    .border_color(ThemeTokens::color(tokens.border))
                                    .text_size(px(FONT_MD))
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .text_color(ThemeTokens::color(tokens.text))
                                    .child("表空间与物理存储参数"),
                            )
                            .children(kv.into_iter().enumerate().map(|(ix, (k, v))| {
                                div()
                                    .px(px(SPACE_SM))
                                    .py(px(SPACE_MD))
                                    .bg(ThemeTokens::color(if ix % 2 == 1 {
                                        tokens.table_stripe
                                    } else {
                                        tokens.surface
                                    }))
                                    .border_b_1()
                                    .border_color(ThemeTokens::color(tokens.border_subtle))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(SPACE_LG))
                                    .child(
                                        div()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .child(k),
                                    )
                                    .child(
                                        div()
                                            .font_family(active_mono_font())
                                            .text_size(px(FONT_SM))
                                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child(v),
                                    )
                            })),
                    )
                    .when(st.partitioned || !st.partitions.is_empty(), |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(SPACE_MD))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_MD))
                                        .child(
                                            div()
                                                .text_size(px(FONT_MD))
                                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                .text_color(ThemeTokens::color(tokens.text))
                                                .child(format!("分区清单 ({})", st.partitions.len())),
                                        )
                                        .when_some(st.partitioning_type.clone(), |d2, ptype| {
                                            d2.child(pill_badge(
                                                ptype,
                                                tokens.primary,
                                                tokens.primary_soft,
                                            ))
                                        }),
                                )
                                .child(if st.partitions.is_empty() {
                                    div()
                                        .py(px(SPACE_MD))
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.text_muted))
                                        .child("未查询到分区明细（请确认账号具备 ALL_TAB_PARTITIONS / USER_TAB_PARTITIONS 权限）。")
                                        .into_any_element()
                                } else {
                                    div()
                                        .border_y_1()
                                        .border_color(ThemeTokens::color(tokens.border_subtle))
                                        .overflow_hidden()
                                        .flex()
                                        .flex_col()
                                        .child(
                                            table_head_strip(tokens)
                                                .child(div().w(px(36.0)).flex_shrink_0().child("#"))
                                                .child(
                                                    div().w(px(160.0)).flex_shrink_0().child("分区名"),
                                                )
                                                .child(
                                                    div().w(px(120.0)).flex_shrink_0().child("表空间"),
                                                )
                                                .child(
                                                    div().w(px(84.0)).flex_shrink_0().child("压缩"),
                                                )
                                                .child(
                                                    div()
                                                        .w(px(84.0))
                                                        .flex_shrink_0()
                                                        .child("估算行数"),
                                                )
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .child("分区上限 (HIGH_VALUE)"),
                                                ),
                                        )
                                        .children(partition_rows)
                                        .into_any_element()
                                }),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_mysql_props_tab(
        &self,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let Some(ref form) = self.mysql_props else {
            return PanelEmpty::render(
                IconName::Settings,
                "当前连接不支持 MySQL 表属性面板",
                None,
                tokens,
            )
            .into_any_element();
        };

        div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("od-mysql-props-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .p(px(SPACE_XL))
                    .child(
                        div()
                            .w_full()
                            .max_w(px(880.0))
                            .mx_auto()
                            .flex()
                            .flex_col()
                            .gap(px(SPACE_LG))
                            .child(group_header(
                                "MySQL / MariaDB 表级物理属性",
                                None,
                                None,
                                tokens,
                            ))
                            .child(
                                form_row()
                                    .child(labeled_field(
                                        "存储引擎 (ENGINE)",
                                        Input::new(&form.engine).into_any_element(),
                                        None,
                                        tokens,
                                    ))
                                    .child(labeled_field(
                                        "自增起始值 (AUTO_INCREMENT)",
                                        Input::new(&form.auto_increment).into_any_element(),
                                        None,
                                        tokens,
                                    )),
                            )
                            .child(
                                form_row()
                                    .child(labeled_field(
                                        "字符集 (DEFAULT CHARSET)",
                                        Input::new(&form.charset).into_any_element(),
                                        None,
                                        tokens,
                                    ))
                                    .child(labeled_field(
                                        "排序规则 (COLLATE)",
                                        Input::new(&form.collation).into_any_element(),
                                        None,
                                        tokens,
                                    )),
                            )
                            .child(labeled_field(
                                "表注释 (COMMENT)",
                                Input::new(&form.table_comment).into_any_element(),
                                None,
                                tokens,
                            ))
                            .when_some(form.error.clone(), |d, err| {
                                d.child(inline_feedback_banner(false, err, tokens))
                            })
                            .when_some(form.preview_editor.clone(), |d, ed| {
                                d.child(
                                    div()
                                        .h(px(140.0))
                                        .rounded(ThemeTokens::radius_md())
                                        .bg(ThemeTokens::color(tokens.surface))
                                        .border_1()
                                        .border_color(ThemeTokens::color(tokens.border_subtle))
                                        .overflow_hidden()
                                        .child(
                                            Editor::new(&ed)
                                                .h_full()
                                                .appearance(false)
                                                .bordered(false)
                                                .readonly(true),
                                        ),
                                )
                            }),
                    ),
            )
            .child(
                action_bar(tokens)
                    .child(
                        Button::new("mysql-props-preview")
                            .outline()
                            .icon(IconName::Eye)
                            .label("预览 ALTER TABLE")
                            .disabled(form.busy)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.preview_mysql_props(window, cx);
                            })),
                    )
                    .child(
                        Button::new("mysql-props-exec")
                            .primary()
                            .icon(IconName::Save)
                            .label("执行属性变更")
                            .loading(form.busy)
                            .disabled(form.busy)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.execute_mysql_props(window, cx);
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_relations_tab(
        &self,
        detail: &ObjectDetail,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let render_fk_list = |prefix: &'static str, fks: &[ForeignKeyInfo], inbound: bool| {
            let items = fks.iter().enumerate().map(|(i, fk)| {
                let target_schema = fk.referenced_schema.clone();
                let target_table = fk.referenced_table.clone();
                let target_table_for_data = target_table.clone();
                let target_schema_for_data = target_schema.clone();
                let (lhs_text, rhs_text) = if inbound {
                    (
                        format!("{}.{}", fk.referenced_table, fk.referenced_column),
                        format!("{}.{}", detail.name, fk.column),
                    )
                } else {
                    (
                        format!("{}.{}", detail.name, fk.column),
                        format!("{}.{}", fk.referenced_table, fk.referenced_column),
                    )
                };
                div()
                    .py(px(SPACE_MD))
                    .border_b_1()
                    .border_color(ThemeTokens::color(tokens.border_subtle))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(SPACE_MD))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(px(SPACE_XS))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(px(SPACE_XS))
                                    .child(key_badge("FK", tokens))
                                    .child(
                                        div()
                                            .truncate()
                                            .font_family(active_mono_font())
                                            .text_size(px(FONT_MD))
                                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                                            .text_color(ThemeTokens::color(tokens.primary))
                                            .child(lhs_text),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.text_muted))
                                            .child("→"),
                                    )
                                    .child(key_badge("PK", tokens))
                                    .child(
                                        div()
                                            .truncate()
                                            .font_family(active_mono_font())
                                            .text_size(px(FONT_MD))
                                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                                            .text_color(ThemeTokens::color(tokens.warning))
                                            .child(rhs_text),
                                    ),
                            )
                            .when_some(fk.name.clone(), |d, cname| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_XS))
                                        .child(
                                            div()
                                                .px(px(SPACE_XS))
                                                .rounded(ThemeTokens::radius_xs())
                                                .bg(ThemeTokens::color(tokens.kbd_bg))
                                                .font_family(active_mono_font())
                                                .text_size(px(FONT_XS))
                                                .text_color(ThemeTokens::color(
                                                    tokens.text_secondary,
                                                ))
                                                .child(cname),
                                        ),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_XS))
                            .child(
                                Button::new(gpui_kit::SharedString::from(format!("{prefix}-data-{i}")))
                                    .ghost()
                                    .small()
                                    .icon(IconName::Table2)
                                    .label("打开数据")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_table_data(
                                            target_schema_for_data.clone(),
                                            target_table_for_data.clone(),
                                            cx,
                                        );
                                    })),
                            )
                            .child(
                                Button::new(gpui_kit::SharedString::from(format!("{prefix}-struct-{i}")))
                                    .ghost()
                                    .small()
                                    .icon(IconName::ExternalLink)
                                    .label("查看结构")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_table_detail(
                                            target_schema.clone(),
                                            target_table.clone(),
                                            cx,
                                        );
                                    })),
                            ),
                    )
            });

            div().flex().flex_col().children(items)
        };

        div()
            .id("od-relations-scroll")
            .size_full()
            .min_h_0()
            .overflow_y_scrollbar()
            .p(px(SPACE_XL))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_XL))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .pb(px(SPACE_SM))
                                    .border_b_1()
                                    .border_color(ThemeTokens::color(tokens.border))
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_SM))
                                    .child(tinted_badge("↗ OUTBOUND", tokens.primary, tokens))
                                    .child(
                                        div()
                                            .text_size(px(FONT_MD))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child(format!(
                                                "出向外键 — 引用其他表 ({})",
                                                detail.foreign_keys.len()
                                            )),
                                    ),
                            )
                            .child(if detail.foreign_keys.is_empty() {
                                div()
                                    .py(px(SPACE_MD))
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_muted))
                                    .child("无出向外键引用")
                                    .into_any_element()
                            } else {
                                render_fk_list("fk-out", &detail.foreign_keys, false).into_any_element()
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .pb(px(SPACE_SM))
                                    .border_b_1()
                                    .border_color(ThemeTokens::color(tokens.border))
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_SM))
                                    .child(tinted_badge(
                                        "↙ INBOUND",
                                        tokens.object_matview,
                                        tokens,
                                    ))
                                    .child(
                                        div()
                                            .text_size(px(FONT_MD))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child(format!(
                                                "入向外键 — 被其他表引用 ({})",
                                                self.incoming_fks.len()
                                            )),
                                    ),
                            )
                            .child(if self.incoming_fks.is_empty() {
                                div()
                                    .py(px(SPACE_MD))
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_muted))
                                    .child("暂无其他表通过外键引用当前表")
                                    .into_any_element()
                            } else {
                                render_fk_list("fk-in", &self.incoming_fks, true).into_any_element()
                            }),
                    ),
            )
    }

    fn render_ddl_tab(&self, tokens: &ThemeTokens, cx: &mut Context<Self>) -> impl IntoElement {
        let db_type = self.db_type(cx);
        let line_cnt = if self.ddl_text.is_empty() {
            0
        } else {
            self.ddl_text.lines().count()
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                sub_toolbar(tokens)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_SM))
                            .child(db_type_badge(db_type, tokens))
                            .child(object_type_badge(None, "READ-ONLY DDL", tokens))
                            .when(line_cnt > 0, |d| {
                                d.child(
                                    div()
                                        .font_family(active_mono_font())
                                        .text_size(px(FONT_XS))
                                        .text_color(ThemeTokens::color(tokens.text_muted))
                                        .child(format!("{line_cnt} lines")),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_SM))
                            .child(
                                Button::new("od-copy-ddl")
                                    .ghost()
                                    .small()
                                    .icon(IconName::Copy)
                                    .label("复制 DDL")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            this.ddl_text.clone(),
                                        ));
                                        this.app_state.update(cx, |s, cx| {
                                            s.set_status(
                                                WorkspaceStatus {
                                                    kind: StatusKind::Success,
                                                    text: "已复制表 DDL 到剪贴板".into(),
                                                    detail: None,
                                                },
                                                cx,
                                            );
                                        });
                                    })),
                            )
                            .child(
                                Button::new("od-open-sql-ddl")
                                    .secondary()
                                    .small()
                                    .icon(IconName::FileCode)
                                    .label("在 SQL 工作台打开")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.open_ddl_in_sql(cx);
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .bg(ThemeTokens::color(tokens.surface))
                    .overflow_hidden()
                    .child(if let Some(ref ed) = self.ddl_editor {
                        Editor::new(ed)
                            .h_full()
                            .appearance(false)
                            .bordered(false)
                            .readonly(true)
                            .into_any_element()
                    } else {
                        PanelEmpty::render(IconName::FileCode, "暂无 DDL 内容", None, tokens)
                            .into_any_element()
                    }),
            )
    }
}

impl Render for ObjectDetailWorkspaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = self.app_state.read(cx).tokens();
        let db_type = self.db_type(cx);
        let tabs = visible_detail_tabs(db_type);
        let designer_dirty = self.designer_dirty;
        let is_docked = window.viewport_size().width >= px(WIDE_DOCK_BREAKPOINT);
        let open_data_is_primary = !matches!(
            self.active_tab,
            ObjectDetailTab::Designer | ObjectDetailTab::MySqlProperties
        );

        let col_count = self.detail.as_ref().map(|d| d.columns.len());
        let idx_count = self.detail.as_ref().map(|d| d.indexes.len());
        let rel_count = self
            .detail
            .as_ref()
            .map(|d| d.foreign_keys.len() + self.incoming_fks.len());
        let entity_menu = cx.entity().clone();

        // Single unified identity & action header (`TOOLBAR_HEIGHT = 36px`), zero duplicate title rows in narrow mode,
        // destructive `删除表` tucked at the bottom of the `…` overflow menu per Winc guidelines.
        let summary_bar = {
            let pk_label = self
                .detail
                .as_ref()
                .filter(|d| !d.primary_keys.is_empty())
                .map(|d| format!("PK: {}", d.primary_keys.join(", ")));
            let fk_total = self
                .detail
                .as_ref()
                .map(|d| d.foreign_keys.len() + self.incoming_fks.len());
            let obj_type = self
                .detail
                .as_ref()
                .map(|d| {
                    if d.object_type.is_empty() {
                        "TABLE".to_string()
                    } else {
                        d.object_type.clone()
                    }
                })
                .unwrap_or_else(|| "TABLE".to_string());
            let display_name = self
                .detail
                .as_ref()
                .map(|d| d.name.clone())
                .unwrap_or_else(|| self.object_name.clone());
            let display_schema = self
                .detail
                .as_ref()
                .and_then(|d| d.schema_name.clone())
                .or_else(|| self.schema_name.clone());
            let remarks = self
                .detail
                .as_ref()
                .and_then(|d| d.remarks.as_deref())
                .map(str::trim)
                .filter(|r| !r.is_empty())
                .map(ToString::to_string);

            let ent_more = entity_menu.clone();
            let more_menu_btn = Button::new("od-more-actions")
                .ghost()
                .small()
                .icon(IconName::Ellipsis)
                .tooltip("表生命周期操作")
                .dropdown_menu(move |menu: PopupMenu, _, _| {
                    let e_create = ent_more.clone();
                    let e_rename = ent_more.clone();
                    let e_drop = ent_more.clone();
                    menu.min_w(px(184.0))
                        .item(
                            PopupMenuItem::new("新建表（可视化建表）…")
                                .icon(IconName::Plus)
                                .on_click(move |_, window, cx| {
                                    e_create.update(cx, |this, cx| {
                                        this.open_lifecycle(TableLifecycleMode::Create, window, cx);
                                    });
                                }),
                        )
                        .item(
                            PopupMenuItem::new("重命名当前表…")
                                .icon(IconName::Pencil)
                                .on_click(move |_, window, cx| {
                                    e_rename.update(cx, |this, cx| {
                                        this.open_lifecycle(TableLifecycleMode::Rename, window, cx);
                                    });
                                }),
                        )
                        .separator()
                        .item(
                            PopupMenuItem::new("删除当前表…")
                                .icon(IconName::Trash)
                                .danger()
                                .on_click(move |_, window, cx| {
                                    e_drop.update(cx, |this, cx| {
                                        this.open_lifecycle(TableLifecycleMode::Drop, window, cx);
                                    });
                                }),
                        )
                });

            let (tbl_fg, tbl_bg, tbl_border) = tokens.badge_tint(tokens.object_table);
            workspace_toolbar(&tokens)
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_SM))
                        .child(
                            div()
                                .size(px(22.0))
                                .rounded(ThemeTokens::radius_sm())
                                .bg(tbl_bg)
                                .border_1()
                                .border_color(tbl_border)
                                .flex()
                                .items_center()
                                .justify_center()
                                .flex_shrink_0()
                                .child(
                                    Icon::new(IconName::Table)
                                        .size(px(ICON_SM))
                                        .text_color(tbl_fg),
                                ),
                        )
                        .child(
                            div()
                                .max_w(px(240.0))
                                .truncate()
                                .text_size(px(FONT_MD))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(ThemeTokens::color(tokens.text))
                                .child(display_name),
                        )
                        .child(object_type_badge(None, obj_type, &tokens))
                        .child(db_type_badge(db_type, &tokens))
                        .when_some(display_schema, |el, sc| {
                            el.child(tinted_badge(sc, tokens.text_secondary, &tokens))
                        })
                        .when_some(pk_label, |el, pk| {
                            el.child(tinted_badge(pk, tokens.warning, &tokens))
                        })
                        .when_some(remarks, |el, r| {
                            el.child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_muted))
                                    .child(r),
                            )
                        }),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_SM))
                        .when_some(
                            col_count.zip(idx_count).zip(fk_total),
                            |el, ((cc, ic), fkc)| {
                                el.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_MD))
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.text_muted))
                                        .child(format!("{cc} 字段 · {ic} 索引 · {fkc} 外键")),
                                )
                            },
                        )
                        .when(!is_docked, |d| {
                            let mut open_btn = Button::new("od-open-data")
                                .small()
                                .icon(IconName::Table2)
                                .label("打开数据")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let sc = this.schema_name.clone();
                                    let name = this.object_name.clone();
                                    this.open_table_data(sc, name, cx);
                                }));
                            open_btn = if open_data_is_primary {
                                open_btn.primary()
                            } else {
                                open_btn.secondary()
                            };
                            d.child(hairline_v(14.0, &tokens))
                                .child(open_btn)
                                .child(
                                    Button::new("od-open-ddl-inline")
                                        .ghost()
                                        .small()
                                        .icon(IconName::FileCode)
                                        .label("SQL 打开 DDL")
                                        .disabled(self.ddl_text.is_empty())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.open_ddl_in_sql(cx);
                                        })),
                                )
                                .child(
                                    Button::new("od-refresh")
                                        .ghost()
                                        .small()
                                        .icon(IconName::RefreshCw)
                                        .tooltip("刷新结构")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.reload(window, cx);
                                        })),
                                )
                        })
                        .child(more_menu_btn),
                )
        };

        let tab_bar = div()
            .flex()
            .items_center()
            .gap(px(SPACE_XS))
            .children(tabs.iter().enumerate().map(|(ix, &t)| {
                let active = t == self.active_tab;
                let (tab_icon, tab_title, tab_cnt, tab_accent) = match t {
                    ObjectDetailTab::Columns => (
                        Some(IconName::Table2),
                        "字段",
                        col_count,
                        tokens.object_table,
                    ),
                    ObjectDetailTab::Indexes => (
                        Some(IconName::Key),
                        "索引",
                        idx_count,
                        tokens.object_routine,
                    ),
                    ObjectDetailTab::OracleStorage => (
                        Some(IconName::Database),
                        "存储与分区",
                        None,
                        tokens.object_trigger,
                    ),
                    ObjectDetailTab::MySqlProperties => (
                        Some(IconName::Settings),
                        "表属性",
                        None,
                        tokens.object_matview,
                    ),
                    ObjectDetailTab::Relations => (
                        Some(IconName::Link),
                        "外键关系",
                        rel_count,
                        tokens.primary,
                    ),
                    ObjectDetailTab::Ddl => (
                        Some(IconName::FileCode),
                        "DDL",
                        None,
                        tokens.code_keyword,
                    ),
                    ObjectDetailTab::Designer => (
                        Some(IconName::Pencil),
                        "表设计器",
                        None,
                        tokens.primary,
                    ),
                };
                accent_sub_tab_pill(
                    ("object-detail-tab", ix),
                    tab_icon,
                    tab_title,
                    tab_cnt,
                    t == ObjectDetailTab::Designer && designer_dirty,
                    active,
                    tab_accent,
                    &tokens,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.active_tab = t;
                        this.sync_header_dock(cx);
                        cx.notify();
                    }),
                )
            }));

        let content = if self.loading {
            PanelLoading::render("正在加载对象结构...", &tokens).into_any_element()
        } else if let Some(ref err) = self.error {
            div()
                .p(px(SPACE_XL))
                .child(ErrorBanner::render(
                    "od-retry",
                    err.clone(),
                    Some(cx.listener(|this, _, window, cx| this.reload(window, cx))),
                    &tokens,
                ))
                .into_any_element()
        } else if let Some(detail) = self.detail.clone() {
            match self.active_tab {
                ObjectDetailTab::Columns => {
                    self.render_columns_tab(&detail, &tokens).into_any_element()
                }
                ObjectDetailTab::Indexes => {
                    self.render_indexes_tab(&detail, &tokens).into_any_element()
                }
                ObjectDetailTab::OracleStorage => {
                    self.render_oracle_storage_tab(&tokens).into_any_element()
                }
                ObjectDetailTab::MySqlProperties => self
                    .render_mysql_props_tab(&tokens, cx)
                    .into_any_element(),
                ObjectDetailTab::Relations => self
                    .render_relations_tab(&detail, &tokens, cx)
                    .into_any_element(),
                ObjectDetailTab::Ddl => self.render_ddl_tab(&tokens, cx).into_any_element(),
                ObjectDetailTab::Designer => {
                    if let Some(ref designer) = self.designer {
                        designer.clone().into_any_element()
                    } else {
                        PanelEmpty::render(IconName::Settings, "设计器尚未初始化", None, &tokens)
                            .into_any_element()
                    }
                }
            }
        } else {
            PanelEmpty::render(IconName::Table, "暂无表结构详情", None, &tokens).into_any_element()
        };

        div()
            .relative()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .bg(ThemeTokens::color(tokens.surface))
            .child(summary_bar)
            .child(sub_toolbar(&tokens).child(tab_bar))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(content),
            )
            .when_some(self.lifecycle_panel.clone(), |d, panel| d.child(panel))
    }
}

/// Format Oracle extent byte sizes cleanly for display.
pub fn format_oracle_bytes(bytes: i64) -> String {
    if bytes < 0 {
        return "-".into();
    }
    const KB: i64 = 1024;
    const MB: i64 = 1024 * 1024;
    const GB: i64 = 1024 * 1024 * 1024;
    if bytes >= GB {
        format!("{:.2} GB ({bytes} B)", bytes as f64 / GB as f64)
    } else if bytes >= MB {
        format!("{:.2} MB ({bytes} B)", bytes as f64 / MB as f64)
    } else if bytes >= KB {
        format!("{:.1} KB ({bytes} B)", bytes as f64 / KB as f64)
    } else {
        format!("{bytes} B")
    }
}

trait DetailWhenExt: Sized {
    fn when(self, cond: bool, f: impl FnOnce(Self) -> Self) -> Self {
        if cond { f(self) } else { self }
    }
    fn when_some<T>(self, opt: Option<T>, f: impl FnOnce(Self, T) -> Self) -> Self {
        match opt {
            Some(v) => f(self, v),
            None => self,
        }
    }
}

impl DetailWhenExt for gpui_kit::Div {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dialect_tabs_gate_oracle_storage_and_mysql_properties() {
        let mysql_tabs = visible_detail_tabs(DbType::MySql);
        assert!(mysql_tabs.contains(&ObjectDetailTab::MySqlProperties));
        assert!(!mysql_tabs.contains(&ObjectDetailTab::OracleStorage));

        let oracle_tabs = visible_detail_tabs(DbType::Oracle);
        assert!(oracle_tabs.contains(&ObjectDetailTab::OracleStorage));
        assert!(!oracle_tabs.contains(&ObjectDetailTab::MySqlProperties));

        let pg_tabs = visible_detail_tabs(DbType::PostgreSql);
        assert!(!pg_tabs.contains(&ObjectDetailTab::OracleStorage));
        assert!(!pg_tabs.contains(&ObjectDetailTab::MySqlProperties));
        assert!(pg_tabs.contains(&ObjectDetailTab::Designer));
        assert_eq!(ObjectDetailTab::Designer.label(true), "表设计器 *");
        assert_eq!(ObjectDetailTab::Designer.label(false), "表设计器");
    }

    #[test]
    fn formats_oracle_extent_bytes_cleanly() {
        assert_eq!(format_oracle_bytes(512), "512 B");
        assert_eq!(format_oracle_bytes(65_536), "64.0 KB (65536 B)");
        assert_eq!(format_oracle_bytes(1_048_576), "1.00 MB (1048576 B)");
        assert_eq!(format_oracle_bytes(-1), "-");
    }
}
