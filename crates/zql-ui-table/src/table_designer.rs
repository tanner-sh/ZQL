use crate::{
    i18n::{
        TableDesignerMsg,
        table_designer::{
            format_diff_added_badge, format_diff_alter_col_new, format_diff_alter_col_old,
            format_diff_idx_new, format_diff_idx_old, format_diff_removed_badge,
            format_executed_ddl_status, format_nn_count, format_no_inline_comments_badge,
            format_outbound_fk_heading, format_pk_columns, format_prod_alter_action,
            format_sub_tab_columns, format_sub_tab_constraints, format_sub_tab_diff,
            format_sub_tab_indexes, format_target_ddl_heading, format_uq_count,
        },
    },
    runtime::{ensure_production_confirmation, run_on_tokio_result, update_weak},
    style::constraint_toggle_pill,
};
use gpui_kit::{
    AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Disableable as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Editor, EditorState, Input, InputEvent, InputState},
        scroll::ScrollableElement as _,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use std::sync::Arc;
use zql_core::{
    ColumnDesign, DbType, ErrorCode, ForeignKeyInfo, IndexDesign, ObjectDetail, StatusKind,
    TableDesignRequest, WorkspaceStatus,
    i18n::{Locale, current_locale},
};
use zql_engine::EngineHub;
use zql_ui_shell::{
    AppState, DiffLineKind, DropdownOption, DropdownSelect, DropdownTone, FONT_MD, FONT_SM,
    ICON_SM, PanelEmpty, ROW_LIST, SPACE_2XS, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XL, SPACE_XS,
    SegmentedControl, SegmentedOption, SegmentedTone, ThemeTokens, WorkbenchEvent,
    active_mono_font, diff_line_row, group_header, hairline_v, inline_feedback_banner, key_badge,
    metadata_row, sub_toolbar, table_head_strip, tinted_badge, zql_icon_button, zql_tool_button,
};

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

    pub fn is_column_modified(&self, col: &DraftColumnSpec) -> bool {
        if col.original_name.is_none() {
            return false;
        }
        self.initial_columns
            .iter()
            .find(|init| init.id == col.id)
            .is_some_and(|init| init != col)
    }

    pub fn is_index_modified(&self, idx: &DraftIndexSpec) -> bool {
        if idx.original_name.is_none() {
            return false;
        }
        self.initial_indexes
            .iter()
            .find(|init| init.id == idx.id)
            .is_some_and(|init| init != idx)
    }

    /// Compute structured `-` / `+` change lines comparing `initial_*` against the current draft
    /// so the DDL Diff sub-view renders high-contrast `diff_del_bg` / `diff_add_bg` rows.
    pub fn compute_structural_diff(&self) -> Vec<(DiffLineKind, String)> {
        self.compute_structural_diff_for(current_locale())
    }

    pub fn compute_structural_diff_for(&self, locale: Locale) -> Vec<(DiffLineKind, String)> {
        fn fmt_col(c: &DraftColumnSpec) -> String {
            let mut parts = vec![c.name.trim().to_string(), c.type_name.trim().to_string()];
            if c.primary_key {
                parts.push("PRIMARY KEY".into());
            } else if !c.nullable {
                parts.push("NOT NULL".into());
            } else {
                parts.push("NULL".into());
            }
            if c.auto_increment {
                parts.push("AUTO_INCREMENT".into());
            }
            if let Some(ref def) = c.default_value
                && !def.trim().is_empty()
            {
                parts.push(format!("DEFAULT {}", def.trim()));
            }
            if !c.comment_value.trim().is_empty() {
                parts.push(format!("COMMENT '{}'", c.comment_value.trim()));
            }
            parts.join(" ")
        }
        fn fmt_idx(i: &DraftIndexSpec) -> String {
            let kind = if i.unique { "UNIQUE INDEX" } else { "INDEX" };
            format!("{kind} {} ({})", i.name.trim(), i.columns.join(", "))
        }

        let mut lines = Vec::new();
        for init in &self.initial_columns {
            if !self.columns.iter().any(|c| c.id == init.id) {
                lines.push((
                    DiffLineKind::Remove,
                    format!("DROP COLUMN {}", fmt_col(init)),
                ));
            }
        }
        for col in &self.columns {
            if col.original_name.is_none() {
                lines.push((DiffLineKind::Add, format!("ADD COLUMN {}", fmt_col(col))));
            } else if let Some(init) = self.initial_columns.iter().find(|c| c.id == col.id)
                && init != col
            {
                lines.push((
                    DiffLineKind::Remove,
                    format_diff_alter_col_old(&fmt_col(init), locale),
                ));
                lines.push((
                    DiffLineKind::Add,
                    format_diff_alter_col_new(&fmt_col(col), locale),
                ));
            }
        }
        let init_order: Vec<usize> = self
            .initial_columns
            .iter()
            .filter(|i| self.columns.iter().any(|c| c.id == i.id))
            .map(|i| i.id)
            .collect();
        let cur_order: Vec<usize> = self
            .columns
            .iter()
            .filter(|c| c.original_name.is_some())
            .map(|c| c.id)
            .collect();
        if init_order != cur_order && lines.is_empty() {
            lines.push((
                DiffLineKind::Add,
                TableDesignerMsg::DiffReorderColumns.get(locale).to_string(),
            ));
        }

        for init in &self.initial_indexes {
            if !self.indexes.iter().any(|i| i.id == init.id) {
                lines.push((DiffLineKind::Remove, format!("DROP {}", fmt_idx(init))));
            }
        }
        for idx in &self.indexes {
            if idx.original_name.is_none() {
                lines.push((DiffLineKind::Add, format!("CREATE {}", fmt_idx(idx))));
            } else if let Some(init) = self.initial_indexes.iter().find(|i| i.id == idx.id)
                && init != idx
            {
                lines.push((
                    DiffLineKind::Remove,
                    format_diff_idx_old(&fmt_idx(init), locale),
                ));
                lines.push((
                    DiffLineKind::Add,
                    format_diff_idx_new(&fmt_idx(idx), locale),
                ));
            }
        }
        lines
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
    _subs: Vec<Subscription>,
}

struct IndexRowInputs {
    id: usize,
    name: Entity<InputState>,
    columns_csv: Entity<InputState>,
    _subs: Vec<Subscription>,
}

#[derive(Clone, Debug)]
pub enum TableDesignerEvent {
    DirtyChanged(bool),
    DesignExecuted,
    ReloadRequested,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum DesignerSubTab {
    #[default]
    Columns,
    Indexes,
    Constraints,
    DiffDdl,
}

/// Visual Table Designer: add/edit/drop/reorder columns, data types, nullable, default, PK,
/// writable column comments (hidden on SQLite & SQL Server), secondary indexes, foreign-key/constraint
/// summary, red/green structural DDL Diff preview, and optimistic `StaleTableDesign` warning.
pub struct TableDefinitionEditor {
    engine: Arc<EngineHub>,
    app_state: Entity<AppState>,
    connection_id: i64,
    draft: TableDesignDraft,
    foreign_keys: Vec<ForeignKeyInfo>,
    active_sub_tab: DesignerSubTab,
    col_inputs: Vec<ColumnRowInputs>,
    idx_inputs: Vec<IndexRowInputs>,

    preview_editor: Option<Entity<EditorState>>,
    preview_statements: Vec<String>,
    stale_warning: Option<String>,
    error_message: Option<String>,
    draft_revision: u64,
    op_revision: u64,
    busy: bool,
    _subs: Vec<Subscription>,
}

/// Pure helper checking whether an async designer preview/execute callback is still current (P2-09).
fn is_designer_op_current(
    current_op_rev: u64,
    req_op_rev: u64,
    current_draft_rev: u64,
    req_draft_rev: u64,
) -> bool {
    current_op_rev == req_op_rev && current_draft_rev == req_draft_rev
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
        let app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        let lang_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                if let WorkbenchEvent::LanguageChanged(locale) = ev {
                    this.refresh_input_placeholders(*locale, window, cx);
                    cx.notify();
                }
            },
        );
        let mut editor = Self {
            engine,
            app_state,
            connection_id,
            draft,
            foreign_keys: detail.foreign_keys.clone(),
            active_sub_tab: DesignerSubTab::Columns,
            col_inputs: Vec::new(),
            idx_inputs: Vec::new(),
            preview_editor: None,
            preview_statements: Vec::new(),
            stale_warning: None,
            error_message: None,
            draft_revision: 0,
            op_revision: 0,
            busy: false,
            _subs: vec![app_state_sub, lang_sub],
        };
        editor.rebuild_inputs(window, cx);
        editor
    }

    fn refresh_input_placeholders(
        &self,
        locale: Locale,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for inp in &self.col_inputs {
            let is_existing = self
                .draft
                .columns
                .iter()
                .find(|c| c.id == inp.id)
                .is_some_and(|c| c.original_name.is_some());
            inp.name.update(cx, |i, cx| {
                i.set_placeholder(TableDesignerMsg::ColNamePlaceholder.get(locale), window, cx);
            });
            inp.type_name.update(cx, |i, cx| {
                i.set_placeholder(TableDesignerMsg::ColTypePlaceholder.get(locale), window, cx);
            });
            inp.default_value.update(cx, |i, cx| {
                i.set_placeholder(
                    TableDesignerMsg::ColDefaultPlaceholder.get(locale),
                    window,
                    cx,
                );
            });
            let cmt_ph = if is_existing {
                TableDesignerMsg::ColCommentExistingPlaceholder.get(locale)
            } else {
                TableDesignerMsg::ColCommentNewPlaceholder.get(locale)
            };
            inp.comment.update(cx, |i, cx| {
                i.set_placeholder(cmt_ph, window, cx);
            });
        }
        for inp in &self.idx_inputs {
            inp.name.update(cx, |i, cx| {
                i.set_placeholder(TableDesignerMsg::IdxNamePlaceholder.get(locale), window, cx);
            });
            inp.columns_csv.update(cx, |i, cx| {
                i.set_placeholder(
                    TableDesignerMsg::IdxColumnsPlaceholder.get(locale),
                    window,
                    cx,
                );
            });
        }
    }

    pub fn reload_from_detail(
        &mut self,
        db_type: DbType,
        detail: &ObjectDetail,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.draft_revision = self.draft_revision.wrapping_add(1);
        self.op_revision = self.op_revision.wrapping_add(1);
        self.busy = false;
        self.draft = TableDesignDraft::from_object_detail(db_type, detail);
        self.foreign_keys = detail.foreign_keys.clone();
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

    fn subscribe_input_live(
        input: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Subscription {
        cx.subscribe_in(input, window, |this, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change | InputEvent::Blur) {
                this.draft_revision = this.draft_revision.wrapping_add(1);
                this.sync_from_inputs(cx);
                this.emit_dirty(cx);
                cx.notify();
            }
        })
    }

    fn make_column_row_inputs(
        col: &DraftColumnSpec,
        locale: Locale,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> ColumnRowInputs {
        let id = col.id;
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(TableDesignerMsg::ColNamePlaceholder.get(locale))
                .default_value(col.name.clone())
        });
        let type_name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(TableDesignerMsg::ColTypePlaceholder.get(locale))
                .default_value(col.type_name.clone())
        });
        let default_value = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(TableDesignerMsg::ColDefaultPlaceholder.get(locale))
                .default_value(col.default_value.clone().unwrap_or_default())
        });
        let comment_ph = if col.original_name.is_some() {
            TableDesignerMsg::ColCommentExistingPlaceholder.get(locale)
        } else {
            TableDesignerMsg::ColCommentNewPlaceholder.get(locale)
        };
        let comment = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(comment_ph)
                .default_value(col.comment_value.clone())
        });
        let subs = vec![
            Self::subscribe_input_live(&name, window, cx),
            Self::subscribe_input_live(&type_name, window, cx),
            Self::subscribe_input_live(&default_value, window, cx),
            Self::subscribe_input_live(&comment, window, cx),
        ];
        ColumnRowInputs {
            id,
            name,
            type_name,
            default_value,
            comment,
            _subs: subs,
        }
    }

    fn make_index_row_inputs(
        idx: &DraftIndexSpec,
        locale: Locale,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> IndexRowInputs {
        let id = idx.id;
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(TableDesignerMsg::IdxNamePlaceholder.get(locale))
                .default_value(idx.name.clone())
        });
        let columns_csv = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(TableDesignerMsg::IdxColumnsPlaceholder.get(locale))
                .default_value(idx.columns.join(", "))
        });
        let subs = vec![
            Self::subscribe_input_live(&name, window, cx),
            Self::subscribe_input_live(&columns_csv, window, cx),
        ];
        IndexRowInputs {
            id,
            name,
            columns_csv,
            _subs: subs,
        }
    }

    fn rebuild_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        self.col_inputs.clear();
        let cols = self.draft.columns.clone();
        for col in &cols {
            self.col_inputs
                .push(Self::make_column_row_inputs(col, locale, window, cx));
        }

        self.idx_inputs.clear();
        let idxs = self.draft.indexes.clone();
        for idx in &idxs {
            self.idx_inputs
                .push(Self::make_index_row_inputs(idx, locale, window, cx));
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
                    .split([',', '\u{FF0C}'])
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
        if self.busy {
            return;
        }
        let locale = self.app_state.read(cx).locale();
        self.sync_from_inputs(cx);
        let id = self.draft.add_column();
        self.draft_revision = self.draft_revision.wrapping_add(1);
        if let Some(col) = self.draft.columns.iter().find(|c| c.id == id).cloned() {
            self.col_inputs
                .push(Self::make_column_row_inputs(&col, locale, window, cx));
        }
        self.active_sub_tab = DesignerSubTab::Columns;
        self.emit_dirty(cx);
        cx.notify();
    }

    fn drop_column(&mut self, id: usize, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.sync_from_inputs(cx);
        self.draft.drop_column(id);
        self.col_inputs.retain(|i| i.id != id);
        self.draft_revision = self.draft_revision.wrapping_add(1);
        self.emit_dirty(cx);
        cx.notify();
    }

    fn move_column(&mut self, idx: usize, delta: isize, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.sync_from_inputs(cx);
        if self.draft.move_column(idx, delta) {
            let target = (idx as isize + delta) as usize;
            self.col_inputs.swap(idx, target);
            self.draft_revision = self.draft_revision.wrapping_add(1);
            self.emit_dirty(cx);
            cx.notify();
        }
    }

    fn add_index(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let locale = self.app_state.read(cx).locale();
        self.sync_from_inputs(cx);
        let id = self.draft.add_index();
        self.draft_revision = self.draft_revision.wrapping_add(1);
        if let Some(idx) = self.draft.indexes.iter().find(|i| i.id == id).cloned() {
            self.idx_inputs
                .push(Self::make_index_row_inputs(&idx, locale, window, cx));
        }
        self.active_sub_tab = DesignerSubTab::Indexes;
        self.emit_dirty(cx);
        cx.notify();
    }

    fn drop_index(&mut self, id: usize, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.sync_from_inputs(cx);
        self.draft.drop_index(id);
        self.idx_inputs.retain(|i| i.id != id);
        self.draft_revision = self.draft_revision.wrapping_add(1);
        self.emit_dirty(cx);
        cx.notify();
    }

    fn preview_ddl(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.sync_from_inputs(cx);
        self.emit_dirty(cx);
        self.active_sub_tab = DesignerSubTab::DiffDdl;
        let req = self.draft.to_request(None);
        let req_draft_rev = self.draft_revision;
        self.op_revision = self.op_revision.wrapping_add(1);
        let op_rev = self.op_revision;
        self.busy = true;
        self.error_message = None;
        self.stale_warning = None;
        cx.notify();

        let engine = self.engine.clone();
        let conn_id = self.connection_id;
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let res =
                run_on_tokio_result(
                    async move { engine.design.preview_design(conn_id, &req).await },
                )
                .await;
            update_weak(&weak, cx, |this, window, cx| {
                if this.op_revision != op_rev {
                    return;
                }
                this.busy = false;
                if !is_designer_op_current(
                    this.op_revision,
                    op_rev,
                    this.draft_revision,
                    req_draft_rev,
                ) {
                    cx.notify();
                    return;
                }
                match res {
                    Ok(resp) => {
                        let loc = this.app_state.read(cx).locale();
                        this.preview_statements = resp.statements.clone();
                        let sql = if resp.statements.is_empty() {
                            TableDesignerMsg::NoChangesSqlComment.get(loc).to_string()
                        } else {
                            resp.statements.join(";\n") + ";"
                        };
                        let db_type = this
                            .app_state
                            .read(cx)
                            .connection_by_id(this.connection_id)
                            .map(|c| c.db_type);
                        this.preview_editor = Some(cx.new(|cx| {
                            zql_ui_shell::configure_sql_editor(
                                EditorState::new(window, cx),
                                db_type,
                            )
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
        if self.busy {
            return;
        }
        self.sync_from_inputs(cx);
        let mut req = self.draft.to_request(None);
        self.op_revision = self.op_revision.wrapping_add(1);
        let op_rev = self.op_revision;
        self.busy = true;
        self.error_message = None;
        self.stale_warning = None;
        cx.notify();

        let locale = self.app_state.read(cx).locale();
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
                format_prod_alter_action(&table, locale),
                Some(TableDesignerMsg::ProdAlterDetail.get(locale).into()),
                cx,
            )
            .await
            {
                Ok(c) => c,
                Err(_) => {
                    update_weak(&weak, cx, |this, _, cx| {
                        if this.op_revision == op_rev {
                            this.busy = false;
                            cx.notify();
                        }
                    });
                    return;
                }
            };
            req.production_confirmation = prod_confirm;

            let res = run_on_tokio_result(async move {
                engine.design.execute_design(conn_id, &req, "desktop").await
            })
            .await;

            update_weak(&weak, cx, |this, _, cx| {
                if this.op_revision != op_rev {
                    return;
                }
                this.busy = false;
                match res {
                    Ok(resp) => {
                        let status_locale = this.app_state.read(cx).locale();
                        this.app_state.update(cx, |s, cx| {
                            s.set_status(
                                WorkspaceStatus {
                                    kind: StatusKind::Success,
                                    text: format_executed_ddl_status(
                                        resp.statements.len(),
                                        status_locale,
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
        let (tokens, locale) = {
            let state = self.app_state.read(cx);
            (state.tokens(), state.locale())
        };
        let show_comments = supports_column_comments(self.draft.db_type);
        let col_count = self.draft.columns.len();
        let idx_count = self.draft.indexes.len();
        let fk_count = self.foreign_keys.len();
        let pk_count = self.draft.columns.iter().filter(|c| c.primary_key).count();
        let nn_count = self
            .draft
            .columns
            .iter()
            .filter(|c| !c.nullable || c.primary_key)
            .count();
        let diff_lines = self.draft.compute_structural_diff_for(locale);
        let diff_count = diff_lines.len();
        let active_sub = self.active_sub_tab;
        let is_busy = self.busy;

        // Compact single-row sub-view navigation + contextual actions (eliminates 3-toolbar stacking)
        let w_cols = cx.weak_entity();
        let w_idxs = cx.weak_entity();
        let w_fks = cx.weak_entity();
        let w_diff = cx.weak_entity();
        let sub_nav = SegmentedControl::new("td-sub-nav-seg")
            .sm()
            .item(
                SegmentedOption::new("td-sub-cols", format_sub_tab_columns(col_count, locale))
                    .selected(active_sub == DesignerSubTab::Columns)
                    .tone(SegmentedTone::Tinted(tokens.object_table))
                    .on_select(move |_, cx| {
                        let _ = w_cols.update(cx, |this, cx| {
                            this.sync_from_inputs(cx);
                            this.active_sub_tab = DesignerSubTab::Columns;
                            cx.notify();
                        });
                    }),
            )
            .item(
                SegmentedOption::new("td-sub-idxs", format_sub_tab_indexes(idx_count, locale))
                    .selected(active_sub == DesignerSubTab::Indexes)
                    .tone(SegmentedTone::Tinted(tokens.object_routine))
                    .on_select(move |_, cx| {
                        let _ = w_idxs.update(cx, |this, cx| {
                            this.sync_from_inputs(cx);
                            this.active_sub_tab = DesignerSubTab::Indexes;
                            cx.notify();
                        });
                    }),
            )
            .item(
                SegmentedOption::new(
                    "td-sub-fks",
                    format_sub_tab_constraints(fk_count + pk_count, locale),
                )
                .selected(active_sub == DesignerSubTab::Constraints)
                .tone(SegmentedTone::Tinted(tokens.primary))
                .on_select(move |_, cx| {
                    let _ = w_fks.update(cx, |this, cx| {
                        this.sync_from_inputs(cx);
                        this.active_sub_tab = DesignerSubTab::Constraints;
                        cx.notify();
                    });
                }),
            )
            .item(
                SegmentedOption::new(
                    "td-sub-diff",
                    if diff_count > 0 {
                        format_sub_tab_diff(diff_count, locale)
                    } else {
                        TableDesignerMsg::SubTabDdlPreview.get(locale).to_string()
                    },
                )
                .selected(active_sub == DesignerSubTab::DiffDdl)
                .tone(SegmentedTone::Tinted(if diff_count > 0 {
                    tokens.warning
                } else {
                    tokens.code_keyword
                }))
                .on_select(move |_, cx| {
                    let _ = w_diff.update(cx, |this, cx| {
                        this.sync_from_inputs(cx);
                        this.emit_dirty(cx);
                        this.active_sub_tab = DesignerSubTab::DiffDdl;
                        cx.notify();
                    });
                }),
            );

        let col_rows = self
            .draft
            .columns
            .iter()
            .zip(self.col_inputs.iter())
            .enumerate()
            .map(|(idx, (col, inp))| {
                let col_id = col.id;
                let is_pk = col.primary_key;
                let is_nullable = col.nullable && !is_pk;
                let is_ai = col.auto_increment;
                let is_new = col.original_name.is_none();
                let is_mod = self.draft.is_column_modified(col);
                let is_fk_col = self
                    .foreign_keys
                    .iter()
                    .any(|fk| fk.column.eq_ignore_ascii_case(&col.name));

                let mut row = div()
                    .relative()
                    .w_full()
                    .min_h(px(ROW_LIST))
                    .px(px(SPACE_LG))
                    .py(px(SPACE_XS))
                    .border_b_1()
                    .border_color(ThemeTokens::color(tokens.border_subtle))
                    .when(is_new, |d| d.bg(ThemeTokens::color(tokens.row_insert_bg)))
                    .when(!is_new && is_mod, |d| {
                        d.bg(ThemeTokens::color_alpha(
                            tokens.row_update_bg,
                            if tokens.mode.is_dark() { 0.45 } else { 0.55 },
                        ))
                    })
                    .flex()
                    .items_center()
                    .gap(px(SPACE_SM));

                if is_new || is_mod {
                    let rail_c = if is_new {
                        tokens.success
                    } else {
                        tokens.warning
                    };
                    row = row.child(
                        div()
                            .absolute()
                            .left_0()
                            .top_0()
                            .bottom_0()
                            .w(px(3.0))
                            .bg(ThemeTokens::color(rail_c)),
                    );
                }

                row = row
                    .child(
                        div()
                            .w(px(56.0))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_2XS))
                            .child(
                                zql_icon_button(("td-up", col_id), IconName::ChevronUp)
                                    .tooltip(TableDesignerMsg::MoveColUpTooltip.get(locale))
                                    .disabled(is_busy || idx == 0)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if this.busy {
                                            return;
                                        }
                                        this.move_column(idx, -1, cx);
                                    })),
                            )
                            .child(
                                zql_icon_button(("td-dn", col_id), IconName::ChevronDown)
                                    .tooltip(TableDesignerMsg::MoveColDownTooltip.get(locale))
                                    .disabled(is_busy || idx + 1 >= col_count)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if this.busy {
                                            return;
                                        }
                                        this.move_column(idx, 1, cx);
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .w(px(164.0))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_XS))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(Input::new(&inp.name).small()),
                            )
                            .when(is_fk_col, |d| d.child(key_badge("FK", &tokens))),
                    )
                    .child(
                        div()
                            .w(px(136.0))
                            .flex_shrink_0()
                            .child(Input::new(&inp.type_name).small()),
                    )
                    .child(
                        div().w(px(62.0)).flex_shrink_0().child(
                            constraint_toggle_pill(
                                ("td-pk", col_id),
                                Some(IconName::Key),
                                "PK",
                                is_pk,
                                is_busy,
                                tokens.warning,
                                &tokens,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    if this.busy {
                                        return;
                                    }
                                    this.sync_from_inputs(cx);
                                    if let Some(c) =
                                        this.draft.columns.iter_mut().find(|c| c.id == col_id)
                                    {
                                        c.primary_key = !c.primary_key;
                                        if c.primary_key {
                                            c.nullable = false;
                                        }
                                    }
                                    this.draft_revision = this.draft_revision.wrapping_add(1);
                                    this.emit_dirty(cx);
                                    cx.notify();
                                },
                            )),
                        ),
                    )
                    .child(
                        div().w(px(68.0)).flex_shrink_0().child(
                            constraint_toggle_pill(
                                ("td-null", col_id),
                                None,
                                if is_nullable {
                                    TableDesignerMsg::ToggleNullable.get(locale)
                                } else {
                                    TableDesignerMsg::ToggleNotNull.get(locale)
                                },
                                !is_nullable,
                                is_pk || is_busy,
                                tokens.danger,
                                &tokens,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    if is_pk || this.busy {
                                        return;
                                    }
                                    this.sync_from_inputs(cx);
                                    if let Some(c) =
                                        this.draft.columns.iter_mut().find(|c| c.id == col_id)
                                    {
                                        c.nullable = !c.nullable;
                                    }
                                    this.draft_revision = this.draft_revision.wrapping_add(1);
                                    this.emit_dirty(cx);
                                    cx.notify();
                                },
                            )),
                        ),
                    )
                    .child(
                        div().w(px(68.0)).flex_shrink_0().child(
                            constraint_toggle_pill(
                                ("td-ai", col_id),
                                None,
                                TableDesignerMsg::ToggleAutoInc.get(locale),
                                is_ai,
                                is_busy,
                                tokens.object_matview,
                                &tokens,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    if this.busy {
                                        return;
                                    }
                                    this.sync_from_inputs(cx);
                                    if let Some(c) =
                                        this.draft.columns.iter_mut().find(|c| c.id == col_id)
                                    {
                                        c.auto_increment = !c.auto_increment;
                                    }
                                    this.draft_revision = this.draft_revision.wrapping_add(1);
                                    this.emit_dirty(cx);
                                    cx.notify();
                                },
                            )),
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
                        zql_icon_button(("td-drop-col", col_id), IconName::Trash)
                            .tooltip(TableDesignerMsg::DeleteColTooltip.get(locale))
                            .disabled(is_busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.busy {
                                    return;
                                }
                                this.drop_column(col_id, cx);
                            })),
                    ),
                )
            });

        let idx_head = (!self.draft.indexes.is_empty()).then(|| {
            table_head_strip(&tokens)
                .gap(px(SPACE_MD))
                .child(
                    div()
                        .w(px(184.0))
                        .flex_shrink_0()
                        .truncate()
                        .child(TableDesignerMsg::IdxHeaderName.get(locale)),
                )
                .child(
                    div()
                        .w(px(148.0))
                        .flex_shrink_0()
                        .truncate()
                        .child(TableDesignerMsg::IdxHeaderType.get(locale)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(TableDesignerMsg::IdxHeaderColumns.get(locale)),
                )
                .child(div().w(px(32.0)).flex_shrink_0())
        });

        let idx_empty = self.draft.indexes.is_empty().then(|| {
            PanelEmpty::render(
                IconName::Key,
                TableDesignerMsg::IdxEmptyTitle.get(locale),
                Some(TableDesignerMsg::IdxEmptyDesc.get(locale).into()),
                &tokens,
            )
        });

        let idx_rows = self
            .draft
            .indexes
            .iter()
            .zip(self.idx_inputs.iter())
            .map(|(idx, inp)| {
                let idx_id = idx.id;
                let is_unique = idx.unique;
                let is_new = idx.original_name.is_none();
                let is_mod = self.draft.is_index_modified(idx);
                let mut row = div()
                    .relative()
                    .w_full()
                    .min_h(px(ROW_LIST))
                    .px(px(SPACE_LG))
                    .py(px(SPACE_XS))
                    .border_b_1()
                    .border_color(ThemeTokens::color(tokens.border_subtle))
                    .when(is_new, |d| d.bg(ThemeTokens::color(tokens.row_insert_bg)))
                    .when(!is_new && is_mod, |d| {
                        d.bg(ThemeTokens::color_alpha(
                            tokens.row_update_bg,
                            if tokens.mode.is_dark() { 0.45 } else { 0.55 },
                        ))
                    })
                    .flex()
                    .items_center()
                    .gap(px(SPACE_MD));
                if is_new || is_mod {
                    row = row.child(div().absolute().left_0().top_0().bottom_0().w(px(3.0)).bg(
                        ThemeTokens::color(if is_new {
                            tokens.success
                        } else {
                            tokens.warning
                        }),
                    ));
                }
                row.child(
                    div()
                        .w(px(184.0))
                        .flex_shrink_0()
                        .child(Input::new(&inp.name).small()),
                )
                .child(div().w(px(148.0)).flex_shrink_0().child({
                    let w_norm = cx.weak_entity();
                    let w_uniq = cx.weak_entity();
                    DropdownSelect::new(("td-idx-type-select", idx_id))
                        .sm()
                        .full_width()
                        .disabled(is_busy)
                        .locale(locale)
                        .item(
                            DropdownOption::new(
                                "td-idx-norm",
                                TableDesignerMsg::IdxNormal.get(locale),
                            )
                            .selected(!is_unique)
                            .on_select(move |_, cx| {
                                let _ = w_norm.update(cx, |this, cx| {
                                    if this.busy {
                                        return;
                                    }
                                    this.sync_from_inputs(cx);
                                    if let Some(i) =
                                        this.draft.indexes.iter_mut().find(|i| i.id == idx_id)
                                    {
                                        i.unique = false;
                                    }
                                    this.draft_revision = this.draft_revision.wrapping_add(1);
                                    this.emit_dirty(cx);
                                    cx.notify();
                                });
                            }),
                        )
                        .item(
                            DropdownOption::new(
                                "td-idx-uniq",
                                TableDesignerMsg::IdxUnique.get(locale),
                            )
                            .selected(is_unique)
                            .tone(DropdownTone::Tinted(tokens.object_routine))
                            .on_select(move |_, cx| {
                                let _ = w_uniq.update(cx, |this, cx| {
                                    if this.busy {
                                        return;
                                    }
                                    this.sync_from_inputs(cx);
                                    if let Some(i) =
                                        this.draft.indexes.iter_mut().find(|i| i.id == idx_id)
                                    {
                                        i.unique = true;
                                    }
                                    this.draft_revision = this.draft_revision.wrapping_add(1);
                                    this.emit_dirty(cx);
                                    cx.notify();
                                });
                            }),
                        )
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(&inp.columns_csv).small()),
                )
                .child(
                    div().w(px(32.0)).flex_shrink_0().child(
                        zql_icon_button(("td-drop-idx", idx_id), IconName::Trash)
                            .tooltip(TableDesignerMsg::DeleteIdxTooltip.get(locale))
                            .disabled(is_busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.busy {
                                    return;
                                }
                                this.drop_index(idx_id, cx);
                            })),
                    ),
                )
            });

        let sub_body = match active_sub {
            DesignerSubTab::Columns => div()
                .flex()
                .flex_col()
                .child(
                    table_head_strip(&tokens)
                        .gap(px(SPACE_SM))
                        .child(
                            div()
                                .w(px(56.0))
                                .flex_shrink_0()
                                .truncate()
                                .child(TableDesignerMsg::ColHeaderOrder.get(locale)),
                        )
                        .child(
                            div()
                                .w(px(164.0))
                                .flex_shrink_0()
                                .truncate()
                                .child(TableDesignerMsg::ColHeaderName.get(locale)),
                        )
                        .child(
                            div()
                                .w(px(136.0))
                                .flex_shrink_0()
                                .truncate()
                                .child(TableDesignerMsg::ColHeaderType.get(locale)),
                        )
                        .child(
                            div()
                                .w(px(62.0))
                                .flex_shrink_0()
                                .truncate()
                                .child(TableDesignerMsg::ColHeaderPk.get(locale)),
                        )
                        .child(
                            div()
                                .w(px(68.0))
                                .flex_shrink_0()
                                .truncate()
                                .child(TableDesignerMsg::ColHeaderNotNull.get(locale)),
                        )
                        .child(
                            div()
                                .w(px(68.0))
                                .flex_shrink_0()
                                .truncate()
                                .child(TableDesignerMsg::ColHeaderAutoInc.get(locale)),
                        )
                        .child(
                            div()
                                .w(px(120.0))
                                .flex_shrink_0()
                                .truncate()
                                .child(TableDesignerMsg::ColHeaderDefault.get(locale)),
                        )
                        .when(show_comments, |d| {
                            d.child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child(TableDesignerMsg::ColHeaderCommentClear.get(locale)),
                            )
                        })
                        .when(!show_comments, |d| d.child(div().flex_1().min_w_0()))
                        .child(div().w(px(32.0)).flex_shrink_0()),
                )
                .children(col_rows)
                .into_any_element(),
            DesignerSubTab::Indexes => div()
                .flex()
                .flex_col()
                .children(idx_head)
                .children(idx_empty)
                .children(idx_rows)
                .into_any_element(),
            DesignerSubTab::Constraints => {
                let pk_cols: Vec<String> = self
                    .draft
                    .columns
                    .iter()
                    .filter(|c| c.primary_key)
                    .map(|c| c.name.clone())
                    .collect();
                let uq_idxs: Vec<String> = self
                    .draft
                    .indexes
                    .iter()
                    .filter(|i| i.unique)
                    .map(|i| format!("{} ({})", i.name, i.columns.join(", ")))
                    .collect();

                div()
                    .p(px(SPACE_XL))
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_XL))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(SPACE_SM))
                            .child(key_badge("PK", &tokens))
                            .child(
                                div()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text))
                                    .child(if pk_cols.is_empty() {
                                        TableDesignerMsg::NoPrimaryKey.get(locale).to_string()
                                    } else {
                                        format_pk_columns(&pk_cols.join(", "), locale)
                                    }),
                            )
                            .child(hairline_v(12.0, &tokens))
                            .child(key_badge("NN", &tokens))
                            .child(
                                div()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                    .child(format_nn_count(nn_count, locale)),
                            )
                            .child(hairline_v(12.0, &tokens))
                            .child(key_badge("UQ", &tokens))
                            .child(
                                div()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                    .child(format_uq_count(uq_idxs.len(), locale)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(group_header(
                                format_outbound_fk_heading(self.foreign_keys.len(), locale),
                                Some(TableDesignerMsg::OutboundFkHint.get(locale).into()),
                                None,
                                &tokens,
                            ))
                            .child(if self.foreign_keys.is_empty() {
                                div()
                                    .py(px(SPACE_MD))
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_muted))
                                    .child(TableDesignerMsg::NoOutboundFks.get(locale))
                                    .into_any_element()
                            } else {
                                div()
                                    .flex()
                                    .flex_col()
                                    .children(self.foreign_keys.iter().map(|fk| {
                                        metadata_row(&tokens)
                                            .child(key_badge("FK", &tokens))
                                            .child(
                                                div()
                                                    .font_family(active_mono_font())
                                                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                    .text_color(ThemeTokens::color(tokens.primary))
                                                    .child(format!(
                                                        "{}.{}",
                                                        self.draft.table_name, fk.column
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .text_color(ThemeTokens::color(
                                                        tokens.text_muted,
                                                    ))
                                                    .child("→"),
                                            )
                                            .child(
                                                div()
                                                    .font_family(active_mono_font())
                                                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                    .text_color(ThemeTokens::color(tokens.warning))
                                                    .child(format!(
                                                        "{}.{}",
                                                        fk.referenced_table, fk.referenced_column
                                                    )),
                                            )
                                            .when_some(fk.name.clone(), |d, cname| {
                                                d.child(tinted_badge(
                                                    cname,
                                                    tokens.text_secondary,
                                                    &tokens,
                                                ))
                                            })
                                    }))
                                    .into_any_element()
                            }),
                    )
                    .into_any_element()
            }
            DesignerSubTab::DiffDdl => {
                let add_cnt = diff_lines
                    .iter()
                    .filter(|(k, _)| *k == DiffLineKind::Add)
                    .count();
                let del_cnt = diff_lines
                    .iter()
                    .filter(|(k, _)| *k == DiffLineKind::Remove)
                    .count();

                div()
                    .p(px(SPACE_XL))
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_XL))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(SPACE_SM))
                            .child(group_header(
                                TableDesignerMsg::DiffSectionTitle.get(locale),
                                None,
                                Some(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_XS))
                                        .child(tinted_badge(
                                            format_diff_added_badge(add_cnt, locale),
                                            tokens.success,
                                            &tokens,
                                        ))
                                        .child(tinted_badge(
                                            format_diff_removed_badge(del_cnt, locale),
                                            tokens.danger,
                                            &tokens,
                                        ))
                                        .into_any_element(),
                                ),
                                &tokens,
                            ))
                            .child(if diff_lines.is_empty() {
                                div()
                                    .py(px(SPACE_MD))
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_muted))
                                    .child(TableDesignerMsg::DiffEmptyHint.get(locale))
                                    .into_any_element()
                            } else {
                                div()
                                    .rounded(ThemeTokens::radius_md())
                                    .border_1()
                                    .border_color(ThemeTokens::color(tokens.border_subtle))
                                    .overflow_hidden()
                                    .flex()
                                    .flex_col()
                                    .children(
                                        diff_lines
                                            .into_iter()
                                            .map(|(k, text)| diff_line_row(k, text, &tokens)),
                                    )
                                    .into_any_element()
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(SPACE_SM))
                            .child(group_header(
                                format_target_ddl_heading(
                                    self.draft.db_type.label_for(locale),
                                    self.preview_statements.len(),
                                    locale,
                                ),
                                None,
                                Some(
                                    Button::new("td-refresh-ddl-inline")
                                        .secondary()
                                        .small()
                                        .icon(IconName::RefreshCw)
                                        .label(TableDesignerMsg::BtnGenerateDdl.get(locale))
                                        .loading(self.busy)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.preview_ddl(window, cx);
                                        }))
                                        .into_any_element(),
                                ),
                                &tokens,
                            ))
                            .when(!self.preview_statements.is_empty(), |d| {
                                d.child(
                                    div()
                                        .rounded(ThemeTokens::radius_md())
                                        .border_1()
                                        .border_color(ThemeTokens::color(tokens.border_subtle))
                                        .overflow_hidden()
                                        .flex()
                                        .flex_col()
                                        .children(self.preview_statements.iter().map(|stmt| {
                                            let up = stmt.trim().to_ascii_uppercase();
                                            let kind = if up.contains("DROP ") {
                                                DiffLineKind::Remove
                                            } else {
                                                DiffLineKind::Add
                                            };
                                            diff_line_row(kind, format!("{stmt};"), &tokens)
                                        })),
                                )
                            })
                            .child(if let Some(ref editor) = self.preview_editor {
                                div()
                                    .h(px(200.0))
                                    .rounded(ThemeTokens::radius_md())
                                    .bg(ThemeTokens::color(tokens.surface))
                                    .border_1()
                                    .border_color(ThemeTokens::color(tokens.border_subtle))
                                    .overflow_hidden()
                                    .child(
                                        Editor::new(editor)
                                            .h_full()
                                            .appearance(false)
                                            .bordered(false)
                                            .readonly(true),
                                    )
                                    .into_any_element()
                            } else {
                                div()
                                    .py(px(SPACE_MD))
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_muted))
                                    .child(TableDesignerMsg::PreviewDdlPrompt.get(locale))
                                    .into_any_element()
                            }),
                    )
                    .into_any_element()
            }
        };

        div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            // Compact single-row designer sub-toolbar (`TOOLBAR_HEIGHT = 36px`)
            .child(
                sub_toolbar(&tokens)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_SM))
                            .child(sub_nav)
                            .when(active_sub == DesignerSubTab::Columns, |d| {
                                d.child(
                                    zql_tool_button(
                                        "td-add-col",
                                        IconName::Plus,
                                        Some(TableDesignerMsg::BtnAddColumn.get(locale).into()),
                                    )
                                    .on_click(cx.listener(
                                        |this, _, window, cx| {
                                            this.add_column(window, cx);
                                        },
                                    )),
                                )
                            })
                            .when(active_sub == DesignerSubTab::Indexes, |d| {
                                d.child(
                                    zql_tool_button(
                                        "td-add-idx",
                                        IconName::Plus,
                                        Some(TableDesignerMsg::BtnAddIndex.get(locale).into()),
                                    )
                                    .on_click(cx.listener(
                                        |this, _, window, cx| {
                                            this.add_index(window, cx);
                                        },
                                    )),
                                )
                            })
                            .when(!show_comments, |d| {
                                d.child(tinted_badge(
                                    format_no_inline_comments_badge(
                                        self.draft.db_type.label_for(locale),
                                        locale,
                                    ),
                                    tokens.text_muted,
                                    &tokens,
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
                                    .label(TableDesignerMsg::BtnResetDraft.get(locale))
                                    .disabled(self.busy)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.draft_revision = this.draft_revision.wrapping_add(1);
                                        this.op_revision = this.op_revision.wrapping_add(1);
                                        this.draft.reset();
                                        this.rebuild_inputs(window, cx);
                                        this.preview_editor = None;
                                        this.preview_statements.clear();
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
                                    .label(TableDesignerMsg::BtnPreviewDdl.get(locale))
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
                                    .label(TableDesignerMsg::BtnExecuteDesign.get(locale))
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
                                .label(TableDesignerMsg::BtnReloadStale.get(locale))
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
            // Focused single sub-view body (both vertical and horizontal scrollbars so narrow
            // windows never clip trailing comment inputs or Delete buttons — P2-09).
            .child(
                div()
                    .id("td-scroll-body")
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_scrollbar()
                    .pb(px(SPACE_XL))
                    .child(
                        div()
                            .w_full()
                            .when(active_sub == DesignerSubTab::Columns, |d| {
                                d.min_w(px(if show_comments { 960.0 } else { 780.0 }))
                            })
                            .when(active_sub == DesignerSubTab::Indexes, |d| {
                                d.min_w(px(640.0))
                            })
                            .text_size(px(FONT_MD))
                            .flex()
                            .flex_col()
                            .child(sub_body),
                    ),
            )
    }
}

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
                    generated_expression: None,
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
                    generated_expression: None,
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
        assert_eq!(
            req0.expected_structure_version.as_deref(),
            Some("v1-sha256")
        );

        // Clearing email comment emits Some("")
        let email_id = draft.columns[1].id;
        draft.set_column_comment(email_id, String::new());
        assert!(draft.is_dirty());
        let req1 = draft.to_request(None);
        assert_eq!(req1.columns[0].remarks, None);
        assert_eq!(req1.columns[1].remarks, Some(String::new()));

        // On SQLite, comments are stripped to None
        let mut sqlite_draft =
            TableDesignDraft::from_object_detail(DbType::Sqlite, &sample_detail());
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
        let diff = draft.compute_structural_diff();
        assert!(
            diff.iter()
                .any(|(k, s)| *k == DiffLineKind::Add && s.contains("CREATE"))
        );

        // Modifying existing column marks it modified and emits -/+ diff pair
        draft.columns[0].type_name = "VARCHAR(255)".into();
        assert!(draft.is_column_modified(&draft.columns[0]));
        let diff_mod = draft.compute_structural_diff();
        assert!(
            diff_mod
                .iter()
                .any(|(k, s)| *k == DiffLineKind::Remove && s.contains("ALTER COLUMN"))
        );
        assert!(
            diff_mod
                .iter()
                .any(|(k, s)| *k == DiffLineKind::Add && s.contains("VARCHAR(255)"))
        );

        draft.drop_index(idx_id);
        assert!(draft.indexes.is_empty());
    }

    #[test]
    fn p2_09_designer_revision_guard_rejects_stale_preview_after_edit_or_reset() {
        assert!(is_designer_op_current(1, 1, 5, 5));
        assert!(!is_designer_op_current(2, 1, 5, 5));
        assert!(!is_designer_op_current(1, 1, 6, 5));
    }
}
