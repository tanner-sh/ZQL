//! GPUI table data workspace & editable grid, query builder drawer, object detail & visual
//! table designer, table lifecycle drawer, programmable schema object manager & routine
//! invocation modal, and custom GPUI Canvas ER diagram.

#![allow(clippy::result_large_err)]

pub mod editable_table;
pub mod er_diagram;
pub mod lifecycle;
pub mod object_detail;
pub mod query_builder;
pub mod routine_invoke;
pub mod runtime;
pub mod schema_objects;
pub(crate) mod style;
pub mod table_designer;
pub mod table_workspace;

pub use editable_table::{
    CellEditorModalState, ConflictModalState, EditableTableDelegate, EditableTableEvent,
    EditableTableView, PendingInsertRow, RowKey, SMALL_IMPORT_STAGE_LIMIT_BYTES, StagedEditStore,
    build_fk_navigation_query, find_foreign_key_for_column, format_cell_copy,
    format_row_insert_sql, format_row_text, is_oracle_empty_string_dialect,
    parse_and_validate_inline_edit, parse_inline_edit_value, parse_small_csv_for_staging,
    parse_small_json_for_staging, render_conflict_resolution_modal, validate_cell_value,
};
pub use er_diagram::{
    ErDiagramView, ErEdgeStyle, ErViewport, MAX_ZOOM, MIN_ZOOM, connected_table_set,
    export_er_svg,
};
pub use lifecycle::{
    TableLifecycleEvent, TableLifecycleMode, TableLifecyclePanel, TableLifecycleView,
};
pub use object_detail::{
    ObjectDetailTab, ObjectDetailView, ObjectDetailWorkspaceView, visible_detail_tabs,
};
pub use query_builder::{
    ALL_FILTER_OPERATORS, FilterValueArity, OnApplyQuery, OnCloseDrawer, TableQueryBuilderDrawer,
    filter_operator_arity, filter_operator_label, parse_in_values,
};
pub use routine_invoke::{
    ParsedRoutineParam, RoutineInvokeModal, build_background_call_sql, extract_routine_params,
};
pub use schema_objects::{
    ALL_SCHEMA_OBJECT_KINDS, ObjectStatusFilter, SchemaObjectManagerView, SchemaObjectView,
    supported_schema_object_kinds, supports_schema_object_op,
};
pub use table_designer::{
    DraftColumnSpec, DraftIndexSpec, TableDefinitionEditor, TableDefinitionEditorView,
    TableDesignDraft, TableDesignerEvent, supports_column_comments,
};
pub use table_workspace::{
    ALL_EXPORT_FORMATS, ALL_IMPORT_FORMATS, PAGE_SIZE_OPTIONS, TableWorkspaceView,
    is_row_conflicting, stash_pending_table_query, take_pending_table_query,
};

pub use gpui_kit;
pub use zql_core;
pub use zql_engine;
pub use zql_ui_shell;
