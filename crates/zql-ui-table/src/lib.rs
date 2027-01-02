//! GPUI table data workspace & editable grid, query builder drawer, object detail & visual
//! table designer, table lifecycle drawer, programmable schema object manager & routine
//! invocation modal.

#![allow(clippy::result_large_err)]

pub mod editable_table;
pub mod i18n;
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
    EditableTableView, MAX_BATCH_EDIT_CELLS, PendingInsertRow, RowKey,
    SMALL_IMPORT_STAGE_LIMIT_BYTES, StagedEditStore, build_fk_navigation_query, format_cell_copy,
    format_row_insert_sql_for_db, format_row_text, is_oracle_empty_string_dialect,
    is_valid_decimal_literal, parse_and_validate_inline_edit, parse_inline_edit_value,
    parse_small_csv_for_staging, parse_small_json_for_staging, parse_typed_cell_input,
    render_conflict_resolution_modal_for, supports_empty_string_value, validate_cell_value,
};
pub use lifecycle::{TableLifecycleEvent, TableLifecycleMode, TableLifecyclePanel};
pub use object_detail::{ObjectDetailTab, ObjectDetailWorkspaceView, visible_detail_tabs};
pub use query_builder::{
    ALL_FILTER_OPERATORS, FilterValueArity, OnApplyQuery, OnCloseDrawer, TableQueryBuilderDrawer,
    filter_operator_arity, filter_operator_label_for, parse_in_values,
};
pub use routine_invoke::{
    ParsedRoutineParam, RoutineInvokeModal, build_background_call_sql, extract_routine_params,
};
pub use schema_objects::{
    ALL_SCHEMA_OBJECT_KINDS, ObjectStatusFilter, SchemaObjectManagerView,
    supported_schema_object_kinds, supports_schema_object_op,
};
pub use table_designer::{
    DraftColumnSpec, DraftIndexSpec, TableDefinitionEditor, TableDesignDraft, TableDesignerEvent,
    supports_column_comments,
};
pub use table_workspace::{
    ALL_EXPORT_FORMATS, ALL_IMPORT_FORMATS, PAGE_SIZE_OPTIONS, TableWorkspaceView,
    is_row_conflicting, stash_pending_table_query, take_pending_table_query,
};

pub use gpui_kit;
pub use zql_client;
pub use zql_core;
pub use zql_ui_shell;

#[cfg(test)]
mod tests {
    /// 源码回归守卫：确保 `zql-ui-table` 坚守单轨 `window_overlay`、零链式双 `.border_color()` 覆盖、
    /// 零重复本地条件构建扩展与已淘汰分段原语、保持 `DataTable::bordered(false)`，
    /// 并禁止生产代码残留 `zql_engine`、`tokio`、`std::fs`、原生文件弹窗与 `std::time::Instant`。
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn table_ui_source_guards_enforce_unified_shell_primitives() {
        let src_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut double_border = Vec::new();
        let mut forbidden = Vec::new();
        let mut wasm_forbidden = Vec::new();
        let forbidden_needles = [
            ["open_", "dialog"].concat(),
            ["open_sheet_", "at"].concat(),
            ["segmented_sm_", "item"].concat(),
            ["segmented_sm_tinted_", "item"].concat(),
            ["When", "Ext"].concat(),
        ];
        let wasm_forbidden_needles = [
            ["zql_", "engine"].concat(),
            ["Engine", "Hub"].concat(),
            ["tokio", "::"].concat(),
            ["std::", "fs"].concat(),
            ["prompt_for_", "paths"].concat(),
            ["prompt_for_new_", "path"].concat(),
            ["std::time::", "Instant"].concat(),
        ];

        for entry in std::fs::read_dir(&src_dir).expect("read src dir").flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|e| e != "rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).expect("read source");
            let lines: Vec<&str> = text.lines().collect();
            let mut in_cfg_test = false;
            for (i, line) in lines.iter().enumerate() {
                let trimmed_line = line.trim();
                if trimmed_line.starts_with("#[cfg(test)]")
                    || trimmed_line.starts_with("#[cfg(all(test,")
                {
                    in_cfg_test = true;
                }
                if !trimmed_line.starts_with("//") {
                    for needle in &forbidden_needles {
                        if line.contains(needle) {
                            forbidden.push(format!("{}:{} ({needle})", path.display(), i + 1));
                        }
                    }
                    if !in_cfg_test {
                        for needle in &wasm_forbidden_needles {
                            if line.contains(needle) {
                                wasm_forbidden
                                    .push(format!("{}:{} ({needle})", path.display(), i + 1));
                            }
                        }
                    }
                }
                if !line.contains(".border_color(") {
                    continue;
                }
                for next in lines.iter().skip(i + 1).take(4) {
                    let trimmed = next.trim();
                    if trimmed.contains(".child(")
                        || trimmed.contains(".children(")
                        || trimmed.contains(".hover(")
                        || trimmed.contains(".active(")
                        || trimmed.contains(".group_hover(")
                        || trimmed.contains(".when(")
                        || trimmed.contains("div()")
                        || trimmed.starts_with('}')
                        || trimmed.starts_with("//")
                    {
                        break;
                    }
                    if trimmed.contains(".border_color(") {
                        double_border.push(format!("{}:{}", path.display(), i + 1));
                        break;
                    }
                }
            }
        }

        assert!(
            double_border.is_empty(),
            "chained duplicate .border_color() found:\n{}",
            double_border.join("\n")
        );
        assert!(
            forbidden.is_empty(),
            "forbidden legacy UI patterns found:\n{}",
            forbidden.join("\n")
        );
        assert!(
            wasm_forbidden.is_empty(),
            "forbidden non-cross-platform backend/OS coupling found in production code:\n{}",
            wasm_forbidden.join("\n")
        );

        let editable_src = include_str!("editable_table.rs");
        assert!(
            editable_src.contains("DataTable::new(&self.table_state)")
                && !editable_src.contains(".stripe(true)\n                    .bordered(true)"),
            "EditableTableView DataTable must use .bordered(false) to match ResultGridView"
        );
    }

    #[test]
    fn dropdown_migration_replaces_all_ten_table_selectors_and_preserves_sub_tabs() {
        let table_ws = include_str!("table_workspace.rs");
        assert!(table_ws.contains("\"imp-format-select\""));
        assert!(table_ws.contains("\"imp-conflict-select\""));
        assert!(!table_ws.contains("\"imp-fmt-seg\""));
        assert!(!table_ws.contains("\"imp-cm-seg\""));

        let routine = include_str!("routine_invoke.rs");
        assert!(routine.contains("\"ri-mode-select\""));
        assert!(!routine.contains("\"ri-mode-seg\""));
        assert!(routine.contains("accent_sub_tab_pill("));

        let qb = include_str!("query_builder.rs");
        assert!(qb.contains("\"qb-logic-select\""));
        assert!(qb.contains("\"qb-sdir-select\""));
        assert!(!qb.contains("\"qb-logic-seg\""));
        assert!(!qb.contains("\"qb-sdir-seg\""));

        let lc = include_str!("lifecycle.rs");
        assert!(lc.contains("\"lc-mode-select\""));
        assert!(lc.contains("\"lc-idx-type-select\""));
        assert!(!lc.contains("\"lc-mode-seg\""));
        assert!(!lc.contains("\"lc-idx-type-seg\""));

        let td = include_str!("table_designer.rs");
        assert!(td.contains("\"td-idx-type-select\""));
        assert!(!td.contains("\"td-idx-type-seg\""));
        assert!(td.contains("\"td-sub-nav-seg\""));

        let so = include_str!("schema_objects.rs");
        assert!(so.contains("\"so-status-select\""));
        assert!(so.contains("\"so-kind-select\""));
        assert!(!so.contains("\"so-status-seg\""));
        assert!(!so.contains("\"so-kind-tab\""));
        assert!(so.contains("\"so-sub-tab-seg\""));

        let od = include_str!("object_detail.rs");
        assert!(od.contains("accent_sub_tab_pill("));
    }
}
