use crate::{
    runtime::{ensure_production_confirmation, run_on_tokio, update_weak},
    style::{group_header, segmented_sm_item, table_head_strip, workspace_toolbar},
};
use gpui_kit::{
    AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Render, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Disableable as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Editor, EditorState, Input, InputState},
        scroll::ScrollableElement as _,
    },
    div, px,
};
use zql_core::{
    ColumnDesign, DbType, ErrorCode, IndexDesign, ObjectDetail, StatusKind, TableDesignRequest,
    WorkspaceStatus,
};
use zql_engine::EngineHub;
use zql_ui_shell::{
    AppState, FONT_SM, ICON_SM, ROW_LIST, SPACE_2XS, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XL,
    SPACE_XS, ThemeTokens, hairline_v, inline_feedback_banner, pill_badge, segmented_trough,
};
use std::sync::Arc;

/// SQLite and SQL Server do not support writable inline column comments in ZQL.
pub fn supports_column_comments(db_type: DbType) -> bool {
    !matches!(db_type, DbType::Sqlite | DbType::SqlServer)
}

/// Pure, unit-testable column draft preserving exact tri-state comment semantics:
/// `None` = unchanged, `Some("")` = clear comment, `Some("text")` = set comment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DraftColumnSpec {
    pub id: usize,
    pub original_name: Option<String>,
    pub original_remarks: Option<String>,
    pub name: String,
    pub type_name: String,
    pub nullable: bool,
    pub default_value: Option<String>,
    pub primary_key: bool,
    pub auto_increment: bool,
    /// Tracks whether the user explicitly edited the comment field (so untouched existing columns
    /// serialize `remarks: None` = unchanged, while clearing emits `Some("")`).
    pub comment_touched: bool,
    pub comment_value: String,
}

impl DraftColumnSpec {
    pub fn to_column_design(&self, include_comments: bool) -> ColumnDesign {
        let remarks = if !include_comments {
            None
        } else if self.original_name.is_none() {
            // New column: emit Some(...) only when non-empty
            if self.comment_value.is_empty() {
                None
            } else {
                Some(self.comment_value.clone())
            }
        } else if self.comment_touched {
            // Existing column whose comment was modified (empty string => clear comment)
            Some(self.comment_value.clone())
        } else {
            // Unchanged existing column
            None
        };

        ColumnDesign {
            original_name: self.original_name.clone(),
            name: self.name.trim().to_string(),
            type_name: self.type_name.trim().to_string(),
            nullable: self.nullable && !self.primary_key,
            default_value: self
                .default_value
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string),
            primary_key: self.primary_key,
            auto_increment: self.auto_increment,
            remarks,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DraftIndexSpec {
    pub id: usize,
    pub original_name: Option<String>,
    pub name: String,
    pub unique: bool,
    pub columns: Vec<String>,
}

impl DraftIndexSpec {
    pub fn to_index_design(&self) -> IndexDesign {
        IndexDesign {
            original_name: self.original_name.clone(),
            name: self.name.trim().to_string(),
            unique: self.unique,
            columns: self
                .columns
                .iter()
                .map(|c| c.trim().to_string())
                .filter(|c| !c.is_empty())
                .collect(),
        }
    }
}

/// Pure, unit-testable model backing `TableDefinitionEditor` and Create Table builder.
#[derive(Clone, Debug)]
pub struct TableDesignDraft {
    pub db_type: DbType,
    pub schema_name: Option<String>,
    pub table_name: String,
    pub structure_version: Option<String>,
    pub columns: Vec<DraftColumnSpec>,
    pub indexes: Vec<DraftIndexSpec>,
    initial_columns: Vec<DraftColumnSpec>,
    initial_indexes: Vec<DraftIndexSpec>,
    next_id: usize,
}

impl TableDesignDraft {
    pub fn new_empty(db_type: DbType, schema_name: Option<String>, table_name: String) -> Self {
        let mut draft = Self {
            db_type,
            schema_name,
            table_name,
            structure_version: None,
            columns: Vec::new(),
            indexes: Vec::new(),
            initial_columns: Vec::new(),
            initial_indexes: Vec::new(),
            next_id: 1,
        };
        // Seed a convenient primary key id column for Create Table
        let id_col = DraftColumnSpec {
            id: draft.alloc_id(),
            original_name: None,
            original_remarks: None,
            name: "id".into(),
            type_name: default_id_type(db_type).into(),
            nullable: false,
            default_value: None,
            primary_key: true,
            auto_increment: true,
            comment_touched: false,
            comment_value: String::new(),
        };
        draft.columns.push(id_col);
        draft
    }

    pub fn from_object_detail(db_type: DbType, detail: &ObjectDetail) -> Self {
        let mut next_id = 1usize;
        let columns: Vec<DraftColumnSpec> = detail
            .columns
            .iter()
            .map(|c| {
                let id = next_id;
                next_id += 1;
                DraftColumnSpec {
                    id,
                    original_name: Some(c.name.clone()),
                    original_remarks: c.remarks.clone(),
                    name: c.name.clone(),
                    type_name: c.type_name.clone(),
                    nullable: c.nullable,
                    default_value: c.default_value.clone(),
                    primary_key: c.primary_key,
                    auto_increment: c.auto_increment,
                    comment_touched: false,
                    comment_value: c.remarks.clone().unwrap_or_default(),
                }
            })
            .collect();

        let indexes: Vec<DraftIndexSpec> = detail
            .indexes
            .iter()
            .filter(|i| !i.primary_key_backing)
            .map(|i| {
                let id = next_id;
                next_id += 1;
                DraftIndexSpec {
                    id,
                    original_name: Some(i.name.clone()),
                    name: i.name.clone(),
                    unique: i.unique,
                    columns: i.columns.clone(),
                }
            })
            .collect();

        Self {
            db_type,
            schema_name: detail.schema_name.clone(),
            table_name: detail.name.clone(),
            structure_version: Some(detail.structure_version.clone()),
            initial_columns: columns.clone(),
            initial_indexes: indexes.clone(),
            columns,
            indexes,
            next_id,
        }
    }

    fn alloc_id(&mut self) -> usize {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn add_column(&mut self) -> usize {
        let id = self.alloc_id();
        let idx = self.columns.len() + 1;
        self.columns.push(DraftColumnSpec {
            id,
            original_name: None,
            original_remarks: None,
            name: format!("col_{idx}"),
            type_name: default_text_type(self.db_type).into(),
            nullable: true,
            default_value: None,
            primary_key: false,
            auto_increment: false,
            comment_touched: false,
            comment_value: String::new(),
        });
        id
    }

    pub fn drop_column(&mut self, id: usize) {
        self.columns.retain(|c| c.id != id);
    }

    pub fn move_column(&mut self, index: usize, delta: isize) -> bool {
        let target = index as isize + delta;
        if target >= 0 && (target as usize) < self.columns.len() {
            self.columns.swap(index, target as usize);
            true
        } else {
            false
        }
    }

    pub fn set_column_comment(&mut self, id: usize, new_comment: String) {
        if let Some(col) = self.columns.iter_mut().find(|c| c.id == id) {
            col.comment_value = new_comment;
            let orig = col.original_remarks.as_deref().unwrap_or("");
            col.comment_touched = col.comment_value != orig;
        }
    }

    pub fn add_index(&mut self) -> usize {
        let id = self.alloc_id();
        let idx = self.indexes.len() + 1;
        let first_col = self
            .columns
            .first()
            .map(|c| vec![c.name.clone()])
            .unwrap_or_default();
        self.indexes.push(DraftIndexSpec {
            id,
            original_name: None,
            name: format!("idx_{}_{idx}", self.table_name),
            unique: false,
            columns: first_col,
        });
        id
    }

    pub fn drop_index(&mut self, id: usize) {
        self.indexes.retain(|i| i.id != id);
    }

    pub fn is_dirty(&self) -> bool {
        self.columns != self.initial_columns || self.indexes != self.initial_indexes
    }

    pub fn reset(&mut self) {
        self.columns = self.initial_columns.clone();
        self.indexes = self.initial_indexes.clone();
    }

    pub fn to_request(&self, production_confirmation: Option<String>) -> TableDesignRequest {
        let include_comments = supports_column_comments(self.db_type);
        TableDesignRequest {
            schema_name: self.schema_name.clone(),
            table_name: self.table_name.trim().to_string(),
            columns: self
                .columns
                .iter()
                .filter(|c| !c.name.trim().is_empty())
                .map(|c| c.to_column_design(include_comments))
                .collect(),
            indexes: self
                .indexes
                .iter()
                .filter(|i| !i.name.trim().is_empty() && !i.columns.is_empty())
                .map(DraftIndexSpec::to_index_design)
                .collect(),
            expected_structure_version: self.structure_version.clone(),
            production_confirmation,
        }
    }
}

fn default_id_type(db_type: DbType) -> &'static str {
    match db_type {
        DbType::Sqlite => "INTEGER",
        DbType::PostgreSql => "BIGSERIAL",
        DbType::Oracle | DbType::Dameng | DbType::OceanBaseOracle => "NUMBER(19)",
        _ => "BIGINT",
    }
}

fn default_text_type(db_type: DbType) -> &'static str {
    match db_type {
        DbType::Sqlite => "TEXT",
        DbType::Oracle | DbType::Dameng | DbType::OceanBaseOracle => "VARCHAR2(255)",
        _ => "VARCHAR(255)",
    }
}

struct ColumnRowInputs {
    id: usize,
    name: Entity<InputState>,
    type_name: Entity<InputState>,
    default_value: Entity<InputState>,
    comment: Entity<InputState>,
}

struct IndexRowInputs {
    id: usize,
    name: Entity<InputState>,
    columns_csv: Entity<InputState>,
}

#[derive(Clone, Debug)]
pub enum TableDesignerEvent {
    DirtyChanged(bool),
    DesignExecuted,
    ReloadRequested,
}

/// Visual Table Designer: add/edit/drop/reorder columns, data types, nullable, default, PK,
/// writable column comments (hidden on SQLite & SQL Server), secondary indexes, DDL preview,
/// and optimistic `StaleTableDesign` warning.
pub struct TableDefinitionEditor {
    engine: Arc<EngineHub>,
    app_state: Entity<AppState>,
    connection_id: i64,
    draft: TableDesignDraft,
    col_inputs: Vec<ColumnRowInputs>,
    idx_inputs: Vec<IndexRowInputs>,

    preview_editor: Option<Entity<EditorState>>,
    preview_statements: Vec<String>,
    stale_warning: Option<String>,
    error_message: Option<String>,
    busy: bool,
    _app_state_sub: Subscription,
}

pub type TableDefinitionEditorView = TableDefinitionEditor;

impl EventEmitter<TableDesignerEvent> for TableDefinitionEditor {}

impl TableDefinitionEditor {
    pub fn new(
        engine: Arc<EngineHub>,
        app_state: Entity<AppState>,
        connection_id: i64,
        db_type: DbType,
        detail: &ObjectDetail,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let draft = TableDesignDraft::from_object_detail(db_type, detail);
        let _app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        let mut editor = Self {
            engine,
            app_state,
            connection_id,
            draft,
            col_inputs: Vec::new(),
            idx_inputs: Vec::new(),
            preview_editor: None,
            preview_statements: Vec::new(),
            stale_warning: None,
            error_message: None,
            busy: false,
            _app_state_sub,
        };
        editor.rebuild_inputs(window, cx);
        editor
    }

    pub fn reload_from_detail(
        &mut self,
        db_type: DbType,
        detail: &ObjectDetail,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.draft = TableDesignDraft::from_object_detail(db_type, detail);
        self.preview_editor = None;
        self.preview_statements.clear();
        self.stale_warning = None;
        self.error_message = None;
        self.rebuild_inputs(window, cx);
        cx.emit(TableDesignerEvent::DirtyChanged(false));
        cx.notify();
    }

    pub fn is_dirty(&self) -> bool {
        self.draft.is_dirty()
    }

    fn rebuild_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.col_inputs.clear();
        for col in &self.draft.columns {
            let id = col.id;
            let name = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("列名")
                    .default_value(col.name.clone())
            });
            let type_name = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("类型")
                    .default_value(col.type_name.clone())
            });
            let default_value = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("默认值")
                    .default_value(col.default_value.clone().unwrap_or_default())
            });
            let comment = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("列注释（留空则清除）")
                    .default_value(col.comment_value.clone())
            });
            self.col_inputs.push(ColumnRowInputs {
                id,
                name,
                type_name,
                default_value,
                comment,
            });
        }

        self.idx_inputs.clear();
        for idx in &self.draft.indexes {
            let id = idx.id;
            let name = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("索引名")
                    .default_value(idx.name.clone())
            });
            let columns_csv = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("列名（逗号分隔）")
                    .default_value(idx.columns.join(", "))
            });
            self.idx_inputs.push(IndexRowInputs {
                id,
                name,
                columns_csv,
            });
        }
    }

    /// Synchronize text input states back into `self.draft`.
    fn sync_from_inputs(&mut self, cx: &gpui_kit::App) {
        let include_comments = supports_column_comments(self.draft.db_type);
        for row_inp in &self.col_inputs {
            if let Some(col) = self.draft.columns.iter_mut().find(|c| c.id == row_inp.id) {
                col.name = row_inp.name.read(cx).value().to_string();
                col.type_name = row_inp.type_name.read(cx).value().to_string();
                let def = row_inp.default_value.read(cx).value().to_string();
                col.default_value = if def.trim().is_empty() {
                    None
                } else {
                    Some(def)
                };
            }
            if include_comments {
                let cmt = row_inp.comment.read(cx).value().to_string();
                self.draft.set_column_comment(row_inp.id, cmt);
            }
        }
        for idx_inp in &self.idx_inputs {
            if let Some(idx) = self.draft.indexes.iter_mut().find(|i| i.id == idx_inp.id) {
                idx.name = idx_inp.name.read(cx).value().to_string();
                idx.columns = idx_inp
                    .columns_csv
                    .read(cx)
                    .value()
                    .split([',', '，'])
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
            }
        }
    }

    fn emit_dirty(&self, cx: &mut Context<Self>) {
        cx.emit(TableDesignerEvent::DirtyChanged(self.draft.is_dirty()));
    }

    fn add_column(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_from_inputs(cx);
        let id = self.draft.add_column();
        if let Some(col) = self.draft.columns.iter().find(|c| c.id == id) {
            let name = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("列名")
                    .default_value(col.name.clone())
            });
            let type_name = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("类型")
                    .default_value(col.type_name.clone())
            });
            let default_value = cx.new(|cx| InputState::new(window, cx).placeholder("默认值"));
            let comment = cx.new(|cx| InputState::new(window, cx).placeholder("列注释"));
            self.col_inputs.push(ColumnRowInputs {
                id,
                name,
                type_name,
                default_value,
                comment,
            });
        }
        self.emit_dirty(cx);
        cx.notify();
    }

    fn drop_column(&mut self, id: usize, cx: &mut Context<Self>) {
        self.sync_from_inputs(cx);
        self.draft.drop_column(id);
        self.col_inputs.retain(|i| i.id != id);
        self.emit_dirty(cx);
        cx.notify();
    }

    fn move_column(&mut self, idx: usize, delta: isize, cx: &mut Context<Self>) {
        self.sync_from_inputs(cx);
        if self.draft.move_column(idx, delta) {
            let target = (idx as isize + delta) as usize;
            self.col_inputs.swap(idx, target);
            self.emit_dirty(cx);
            cx.notify();
        }
    }

    fn add_index(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_from_inputs(cx);
        let id = self.draft.add_index();
        if let Some(idx) = self.draft.indexes.iter().find(|i| i.id == id) {
            let name = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("索引名")
                    .default_value(idx.name.clone())
            });
            let columns_csv = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("列名（逗号分隔）")
                    .default_value(idx.columns.join(", "))
            });
            self.idx_inputs.push(IndexRowInputs {
                id,
                name,
                columns_csv,
            });
        }
        self.emit_dirty(cx);
        cx.notify();
    }

    fn drop_index(&mut self, id: usize, cx: &mut Context<Self>) {
        self.sync_from_inputs(cx);
        self.draft.drop_index(id);
        self.idx_inputs.retain(|i| i.id != id);
        self.emit_dirty(cx);
        cx.notify();
    }

    fn preview_ddl(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_from_inputs(cx);
        self.emit_dirty(cx);
        let req = self.draft.to_request(None);
        self.busy = true;
        self.error_message = None;
        self.stale_warning = None;
        cx.notify();

        let engine = self.engine.clone();
        let conn_id = self.connection_id;
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let res = run_on_tokio(async move { engine.design.preview_design(conn_id, &req).await }).await;
            update_weak(&weak, cx, |this, window, cx| {
                this.busy = false;
                match res {
                    Ok(resp) => {
                        this.preview_statements = resp.statements.clone();
                        let sql = if resp.statements.is_empty() {
                            "-- 未检测到表结构变更".to_string()
                        } else {
                            resp.statements.join(";\n") + ";"
                        };
                        this.preview_editor = Some(cx.new(|cx| {
                            EditorState::new(window, cx)
                                .language("sql")
                                .line_number(true)
                                .soft_wrap(true)
                                .default_value(sql)
                        }));
                    }
                    Err(err) if err.code == ErrorCode::StaleTableDesign => {
                        this.stale_warning = Some(err.message);
                    }
                    Err(err) => {
                        this.error_message = Some(err.message);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn execute_design(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_from_inputs(cx);
        let mut req = self.draft.to_request(None);
        self.busy = true;
        self.error_message = None;
        self.stale_warning = None;
        cx.notify();

        let profile = self
            .app_state
            .read(cx)
            .connection_by_id(self.connection_id)
            .cloned();
        let engine = self.engine.clone();
        let app_state = self.app_state.clone();
        let conn_id = self.connection_id;
        let table = self.draft.table_name.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let prod_confirm = match ensure_production_confirmation(
                app_state,
                profile,
                format!("执行表结构设计变更 ({table})"),
                Some("此操作将执行 ALTER TABLE DDL 并修改目标表结构。".into()),
                cx,
            )
            .await
            {
                Ok(c) => c,
                Err(_) => {
                    update_weak(&weak, cx, |this, _, cx| {
                        this.busy = false;
                        cx.notify();
                    });
                    return;
                }
            };
            req.production_confirmation = prod_confirm;

            let res = run_on_tokio(async move {
                engine.design.execute_design(conn_id, &req, "desktop").await
            })
            .await;

            update_weak(&weak, cx, |this, _, cx| {
                this.busy = false;
                match res {
                    Ok(resp) => {
                        this.app_state.update(cx, |s, cx| {
                            s.set_status(
                                WorkspaceStatus {
                                    kind: StatusKind::Success,
                                    text: format!(
                                        "表结构变更已执行（{} 条 DDL）",
                                        resp.statements.len()
                                    ),
                                    detail: None,
                                },
                                cx,
                            );
                        });
                        this.preview_editor = None;
                        cx.emit(TableDesignerEvent::DirtyChanged(false));
                        cx.emit(TableDesignerEvent::DesignExecuted);
                    }
                    Err(err) if err.code == ErrorCode::StaleTableDesign => {
                        this.stale_warning = Some(err.message);
                    }
                    Err(err) => {
                        this.error_message = Some(err.message);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for TableDefinitionEditor {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = self.app_state.read(cx).tokens();
        let show_comments = supports_column_comments(self.draft.db_type);
        let col_count = self.draft.columns.len();

        let col_rows = self
            .draft
            .columns
            .iter()
            .zip(self.col_inputs.iter())
            .enumerate()
            .map(|(idx, (col, inp))| {
                let col_id = col.id;
                let is_pk = col.primary_key;
                let is_nullable = col.nullable;
                let is_ai = col.auto_increment;
                let is_new = col.original_name.is_none();

                let mut row = div()
                    .w_full()
                    .min_h(px(ROW_LIST))
                    .px(px(SPACE_LG))
                    .py(px(SPACE_XS))
                    .border_b_1()
                    .border_color(ThemeTokens::color(tokens.border_subtle))
                    .when(is_new, |d| {
                        d.bg(ThemeTokens::color(tokens.row_insert_bg))
                    })
                    .flex()
                    .items_center()
                    .gap(px(SPACE_SM))
                    .child(
                        div()
                            .w(px(56.0))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_2XS))
                            .child(
                                Button::new(("td-up", col_id))
                                    .ghost()
                                    .small()
                                    .icon(IconName::ChevronUp)
                                    .disabled(idx == 0)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.move_column(idx, -1, cx);
                                    })),
                            )
                            .child(
                                Button::new(("td-dn", col_id))
                                    .ghost()
                                    .small()
                                    .icon(IconName::ChevronDown)
                                    .disabled(idx + 1 >= col_count)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.move_column(idx, 1, cx);
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .w(px(156.0))
                            .flex_shrink_0()
                            .child(Input::new(&inp.name).small()),
                    )
                    .child(
                        div()
                            .w(px(136.0))
                            .flex_shrink_0()
                            .child(Input::new(&inp.type_name).small()),
                    )
                    .child(
                        div().w(px(64.0)).flex_shrink_0().child(
                            Button::new(("td-pk", col_id))
                                .small()
                                .w_full()
                                .icon(IconName::Key)
                                .label("PK")
                                .when(is_pk, |b| b.warning())
                                .when(!is_pk, |b| b.ghost())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.sync_from_inputs(cx);
                                    if let Some(c) =
                                        this.draft.columns.iter_mut().find(|c| c.id == col_id)
                                    {
                                        c.primary_key = !c.primary_key;
                                        if c.primary_key {
                                            c.nullable = false;
                                        }
                                    }
                                    this.emit_dirty(cx);
                                    cx.notify();
                                })),
                        ),
                    )
                    .child(
                        div().w(px(56.0)).flex_shrink_0().child(
                            Button::new(("td-null", col_id))
                                .small()
                                .w_full()
                                .label(if is_nullable { "可空" } else { "非空" })
                                .disabled(is_pk)
                                .when(!is_nullable, |b| b.secondary())
                                .when(is_nullable, |b| b.ghost())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.sync_from_inputs(cx);
                                    if let Some(c) =
                                        this.draft.columns.iter_mut().find(|c| c.id == col_id)
                                    {
                                        c.nullable = !c.nullable;
                                    }
                                    this.emit_dirty(cx);
                                    cx.notify();
                                })),
                        ),
                    )
                    .child(
                        div().w(px(56.0)).flex_shrink_0().child(
                            Button::new(("td-ai", col_id))
                                .small()
                                .w_full()
                                .label("自增")
                                .when(is_ai, |b| b.secondary())
                                .when(!is_ai, |b| b.ghost())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.sync_from_inputs(cx);
                                    if let Some(c) =
                                        this.draft.columns.iter_mut().find(|c| c.id == col_id)
                                    {
                                        c.auto_increment = !c.auto_increment;
                                    }
                                    this.emit_dirty(cx);
                                    cx.notify();
                                })),
                        ),
                    )
                    .child(
                        div()
                            .w(px(120.0))
                            .flex_shrink_0()
                            .child(Input::new(&inp.default_value).small()),
                    );

                if show_comments {
                    row = row.child(
                        div()
                            .flex_1()
                            .min_w(px(140.0))
                            .child(Input::new(&inp.comment).small()),
                    );
                } else {
                    row = row.child(div().flex_1().min_w_0());
                }

                row.child(
                    div().w(px(32.0)).flex_shrink_0().child(
                        Button::new(("td-drop-col", col_id))
                            .ghost()
                            .small()
                            .icon(IconName::Trash)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.drop_column(col_id, cx);
                            })),
                    ),
                )
            });

        let idx_head = (!self.draft.indexes.is_empty()).then(|| {
            table_head_strip(&tokens)
                .gap(px(SPACE_MD))
                .child(div().w(px(184.0)).flex_shrink_0().child("索引名"))
                .child(div().w(px(116.0)).flex_shrink_0().child("索引类型"))
                .child(div().flex_1().min_w_0().child("包含列（逗号分隔）"))
                .child(div().w(px(32.0)).flex_shrink_0())
        });

        let idx_empty = self.draft.indexes.is_empty().then(|| {
            div()
                .px(px(SPACE_LG))
                .py(px(SPACE_MD))
                .text_size(px(FONT_SM))
                .text_color(ThemeTokens::color(tokens.text_muted))
                .child("当前表暂无二级索引，可点击上方「添加二级索引」新建。")
        });

        let idx_rows = self
            .draft
            .indexes
            .iter()
            .zip(self.idx_inputs.iter())
            .map(|(idx, inp)| {
                let idx_id = idx.id;
                let is_unique = idx.unique;
                div()
                    .w_full()
                    .min_h(px(ROW_LIST))
                    .px(px(SPACE_LG))
                    .py(px(SPACE_XS))
                    .border_b_1()
                    .border_color(ThemeTokens::color(tokens.border_subtle))
                    .flex()
                    .items_center()
                    .gap(px(SPACE_MD))
                    .child(
                        div()
                            .w(px(184.0))
                            .flex_shrink_0()
                            .child(Input::new(&inp.name).small()),
                    )
                    .child(
                        div().w(px(116.0)).flex_shrink_0().child(
                            segmented_trough(&tokens)
                                .child(
                                    segmented_sm_item(
                                        ("td-idx-norm", idx_id),
                                        "普通",
                                        !is_unique,
                                        false,
                                        &tokens,
                                    )
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            this.sync_from_inputs(cx);
                                            if let Some(i) = this
                                                .draft
                                                .indexes
                                                .iter_mut()
                                                .find(|i| i.id == idx_id)
                                            {
                                                i.unique = false;
                                            }
                                            this.emit_dirty(cx);
                                            cx.notify();
                                        }),
                                    ),
                                )
                                .child(
                                    segmented_sm_item(
                                        ("td-idx-uniq", idx_id),
                                        "唯一",
                                        is_unique,
                                        false,
                                        &tokens,
                                    )
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            this.sync_from_inputs(cx);
                                            if let Some(i) = this
                                                .draft
                                                .indexes
                                                .iter_mut()
                                                .find(|i| i.id == idx_id)
                                            {
                                                i.unique = true;
                                            }
                                            this.emit_dirty(cx);
                                            cx.notify();
                                        }),
                                    ),
                                ),
                        ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&inp.columns_csv).small()),
                    )
                    .child(
                        div().w(px(32.0)).flex_shrink_0().child(
                            Button::new(("td-drop-idx", idx_id))
                                .ghost()
                                .small()
                                .icon(IconName::Trash)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.drop_index(idx_id, cx);
                                })),
                        ),
                    )
            });

        div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            // Designer toolbar (`TOOLBAR_HEIGHT = 36px`, equal-height `CONTROL_SM` controls)
            .child(
                workspace_toolbar(&tokens)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_SM))
                            .child(
                                Button::new("td-add-col")
                                    .ghost()
                                    .small()
                                    .icon(IconName::Plus)
                                    .label("添加列")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.add_column(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("td-add-idx")
                                    .ghost()
                                    .small()
                                    .icon(IconName::Plus)
                                    .label("添加二级索引")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.add_index(window, cx);
                                    })),
                            )
                            .when(!show_comments, |d| {
                                d.child(hairline_v(14.0, &tokens)).child(pill_badge(
                                    format!("{} 不支持内联列注释", self.draft.db_type.label()),
                                    tokens.text_secondary,
                                    tokens.surface_inset,
                                ))
                            }),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_SM))
                            .child(
                                Button::new("td-reset")
                                    .ghost()
                                    .small()
                                    .label("重置草稿")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.draft.reset();
                                        this.rebuild_inputs(window, cx);
                                        this.preview_editor = None;
                                        this.emit_dirty(cx);
                                        cx.notify();
                                    })),
                            )
                            .child(hairline_v(14.0, &tokens))
                            .child(
                                Button::new("td-preview")
                                    .secondary()
                                    .small()
                                    .icon(IconName::Eye)
                                    .label("预览 DDL")
                                    .loading(self.busy)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.preview_ddl(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("td-execute")
                                    .primary()
                                    .small()
                                    .icon(IconName::Save)
                                    .label("执行表结构变更")
                                    .loading(self.busy)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.execute_design(window, cx);
                                    })),
                            ),
                    ),
            )
            // Optimistic StaleTableDesign warning banner
            .when_some(self.stale_warning.clone(), |d, msg| {
                d.child(
                    div()
                        .flex_shrink_0()
                        .mx(px(SPACE_LG))
                        .mt(px(SPACE_MD))
                        .px(px(SPACE_LG))
                        .py(px(SPACE_MD))
                        .rounded(ThemeTokens::radius_md())
                        .bg(ThemeTokens::color_alpha(tokens.warning, 0.12))
                        .border_1()
                        .border_color(ThemeTokens::color_alpha(tokens.warning, 0.45))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(SPACE_MD))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .overflow_hidden()
                                .flex()
                                .items_center()
                                .gap(px(SPACE_MD))
                                .child(
                                    Icon::new(IconName::TriangleAlert)
                                        .size(px(ICON_SM))
                                        .flex_shrink_0()
                                        .text_color(ThemeTokens::color(tokens.warning)),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .truncate()
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.warning))
                                        .child(format!("[STALE_TABLE_DESIGN] {msg}")),
                                ),
                        )
                        .child(
                            Button::new("td-reload-stale")
                                .warning()
                                .small()
                                .icon(IconName::RefreshCw)
                                .label("重新加载最新结构")
                                .on_click(cx.listener(|_, _, _, cx| {
                                    cx.emit(TableDesignerEvent::ReloadRequested);
                                })),
                        ),
                )
            })
            .when_some(self.error_message.clone(), |d, err| {
                d.child(
                    div()
                        .flex_shrink_0()
                        .mx(px(SPACE_LG))
                        .mt(px(SPACE_MD))
                        .child(inline_feedback_banner(false, err, &tokens)),
                )
            })
            // Scrollable designer body (full-bleed hairline sections, zero redundant card boxes)
            .child(
                div()
                    .id("td-scroll-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .pb(px(SPACE_XL))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(SPACE_XL))
                            // Columns section
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        table_head_strip(&tokens)
                                            .gap(px(SPACE_SM))
                                            .child(div().w(px(56.0)).flex_shrink_0().child("顺序"))
                                            .child(div().w(px(156.0)).flex_shrink_0().child("列名"))
                                            .child(
                                                div().w(px(136.0)).flex_shrink_0().child("数据类型"),
                                            )
                                            .child(div().w(px(64.0)).flex_shrink_0().child("主键"))
                                            .child(div().w(px(56.0)).flex_shrink_0().child("可空"))
                                            .child(div().w(px(56.0)).flex_shrink_0().child("自增"))
                                            .child(
                                                div().w(px(120.0)).flex_shrink_0().child("默认值"),
                                            )
                                            .when(show_comments, |d| {
                                                d.child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .child("列注释（清空即移除注释）"),
                                                )
                                            })
                                            .when(!show_comments, |d| {
                                                d.child(div().flex_1().min_w_0())
                                            })
                                            .child(div().w(px(32.0)).flex_shrink_0()),
                                    )
                                    .children(col_rows),
                            )
                            // Secondary indexes section
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div().px(px(SPACE_LG)).child(group_header(
                                            format!("二级索引 ({})", self.draft.indexes.len()),
                                            None,
                                            None,
                                            &tokens,
                                        )),
                                    )
                                    .children(idx_head)
                                    .children(idx_empty)
                                    .children(idx_rows),
                            )
                            // DDL Preview Box
                            .when_some(self.preview_editor.clone(), |d, editor| {
                                d.child(
                                    div()
                                        .px(px(SPACE_LG))
                                        .flex()
                                        .flex_col()
                                        .gap(px(SPACE_SM))
                                        .child(group_header(
                                            format!(
                                                "DDL 预览（{} 条语句）",
                                                self.preview_statements.len()
                                            ),
                                            None,
                                            None,
                                            &tokens,
                                        ))
                                        .child(
                                            div()
                                                .h(px(180.0))
                                                .rounded(ThemeTokens::radius_md())
                                                .bg(ThemeTokens::color(tokens.surface))
                                                .border_1()
                                                .border_color(ThemeTokens::color(
                                                    tokens.border_subtle,
                                                ))
                                                .overflow_hidden()
                                                .child(
                                                    Editor::new(&editor)
                                                        .h_full()
                                                        .appearance(false)
                                                        .bordered(false)
                                                        .readonly(true),
                                                ),
                                        ),
                                )
                            }),
                    ),
            )
    }
}

trait DesignerWhenExt: Sized {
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

impl DesignerWhenExt for gpui_kit::Div {}
impl DesignerWhenExt for Button {}

#[cfg(test)]
mod tests {
    use super::*;
    use zql_core::ColumnInfo;

    fn sample_detail() -> ObjectDetail {
        ObjectDetail {
            schema_name: Some("public".into()),
            name: "users".into(),
            object_type: "TABLE".into(),
            remarks: None,
            columns: vec![
                ColumnInfo {
                    name: "id".into(),
                    type_name: "BIGINT".into(),
                    column_size: None,
                    decimal_digits: None,
                    nullable: false,
                    default_value: None,
                    primary_key: true,
                    auto_increment: true,
                    remarks: Some("主键ID".into()),
                    extra: None,
                },
                ColumnInfo {
                    name: "email".into(),
                    type_name: "VARCHAR(120)".into(),
                    column_size: None,
                    decimal_digits: None,
                    nullable: false,
                    default_value: None,
                    primary_key: false,
                    auto_increment: false,
                    remarks: Some("邮箱".into()),
                    extra: None,
                },
            ],
            primary_keys: vec!["id".into()],
            indexes: vec![],
            foreign_keys: vec![],
            incoming_foreign_keys: vec![],
            structure_version: "v1-sha256".into(),
        }
    }

    #[test]
    fn writable_column_comment_semantics_unchanged_clear_and_dialect_gating() {
        assert!(supports_column_comments(DbType::MySql));
        assert!(supports_column_comments(DbType::PostgreSql));
        assert!(supports_column_comments(DbType::Oracle));
        assert!(!supports_column_comments(DbType::Sqlite));
        assert!(!supports_column_comments(DbType::SqlServer));

        let mut draft = TableDesignDraft::from_object_detail(DbType::MySql, &sample_detail());
        assert!(!draft.is_dirty());

        // Untouched column serializes remarks = None (unchanged)
        let req0 = draft.to_request(None);
        assert_eq!(req0.columns[0].remarks, None);
        assert_eq!(req0.columns[1].remarks, None);
        assert_eq!(req0.expected_structure_version.as_deref(), Some("v1-sha256"));

        // Clearing email comment emits Some("")
        let email_id = draft.columns[1].id;
        draft.set_column_comment(email_id, String::new());
        assert!(draft.is_dirty());
        let req1 = draft.to_request(None);
        assert_eq!(req1.columns[0].remarks, None);
        assert_eq!(req1.columns[1].remarks, Some(String::new()));

        // On SQLite, comments are stripped to None
        let mut sqlite_draft = TableDesignDraft::from_object_detail(DbType::Sqlite, &sample_detail());
        let eid = sqlite_draft.columns[1].id;
        sqlite_draft.set_column_comment(eid, "ignored".into());
        assert_eq!(sqlite_draft.to_request(None).columns[1].remarks, None);
    }

    #[test]
    fn column_reorder_add_drop_and_secondary_index_drafting() {
        let mut draft = TableDesignDraft::from_object_detail(DbType::PostgreSql, &sample_detail());
        assert!(draft.move_column(1, -1));
        assert_eq!(draft.columns[0].name, "email");
        assert!(draft.is_dirty());

        let new_id = draft.add_column();
        assert_eq!(draft.columns.len(), 3);
        draft.drop_column(new_id);
        assert_eq!(draft.columns.len(), 2);

        let idx_id = draft.add_index();
        assert_eq!(draft.indexes.len(), 1);
        draft.drop_index(idx_id);
        assert!(draft.indexes.is_empty());
    }
}
