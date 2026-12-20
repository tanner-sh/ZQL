//! GPUI SQL Workbench views: Tree-sitter SQL editor with metadata autocomplete & diagnostics,
//! virtualized results grid with pushdown paging/sort/filter & inline edit,
//! custom GPUI Canvas Bar/Line/Pie ResultChart, EXPLAIN insights, Command Console,
//! parameter & 6-format export modals, and History/Snippet/Large-File drawers.

pub mod chart;
pub mod command_console;
pub mod drawers;
pub mod editor;
pub mod explain;
pub mod export_modal;
pub mod params_modal;
pub mod result_grid;
pub mod workspace;

pub use chart::ResultChartView;
pub use command_console::{CommandConsoleView, CommandOnError, ConsoleLogEntry};
pub use drawers::{
    HistoryDrawerTab, InsertSqlCallback, LoadSqlCallback, SqlFileExecutionDrawer,
    SqlFileSubmitHook, SqlFileSubmitRequest, SqlHistoryDrawer, SqlSnippetDrawer,
};
pub use editor::{
    CompletionItem, SqlEditorView, apply_completion_to_text, compute_sql_completions,
    extract_referenced_tables, trailing_identifier,
};
pub use explain::ExplainInsightsView;
pub use export_modal::{SqlExportModal, SqlExportScope};
pub use gpui_kit;
pub use mdd_core;
pub use mdd_dialects;
pub use mdd_engine;
pub use mdd_store;
pub use mdd_ui_shell;
pub use params_modal::{ParamSubmitCallback, ParamValueType, SqlParameterModal};
pub use result_grid::{
    EditCellCallback, ExportCallback, PageCallback, PaneModeCallback, PushdownChangeCallback,
    ResultGridView, ResultSubTab, RetryCallback, SqlResultTableDelegate, parse_edited_cell_value,
};
pub use workspace::{ResultsPaneMode, SqlWorkspaceView};

#[cfg(test)]
mod tests {
    use super::*;
    use mdd_core::{
        CellValue, ResultColumn, SqlResult,
        join_inference::JoinColumn,
    };
    use mdd_ui_shell::{CatalogObjectItem, SchemaCatalog, ThemeTokens};

    #[test]
    fn param_value_type_parsing_and_null() {
        assert_eq!(ParamValueType::Int.parse("42", false), CellValue::Int(42));
        assert_eq!(ParamValueType::Float.parse("3.5", false), CellValue::Float(3.5));
        assert_eq!(ParamValueType::Bool.parse("true", false), CellValue::Bool(true));
        assert_eq!(ParamValueType::String.parse("abc", true), CellValue::Null);
    }

    #[test]
    fn sql_completion_suggests_smart_joins_tables_and_keywords() {
        let mut catalog = SchemaCatalog::default();
        catalog.schemas.push("public".into());
        catalog.tables.push(CatalogObjectItem {
            connection_id: 1,
            schema: Some("public".into()),
            name: "users".into(),
            object_type: "TABLE".into(),
            kind: None,
            comment: Some("用户表".into()),
        });
        catalog.tables.push(CatalogObjectItem {
            connection_id: 1,
            schema: Some("public".into()),
            name: "orders".into(),
            object_type: "TABLE".into(),
            kind: None,
            comment: None,
        });

        let cols = vec![
            (
                "users".to_string(),
                vec![JoinColumn {
                    name: "id".into(),
                    col_type: Some("BIGINT".into()),
                }],
            ),
            (
                "orders".to_string(),
                vec![JoinColumn {
                    name: "user_id".into(),
                    col_type: Some("BIGINT".into()),
                }],
            ),
        ];

        let join_items =
            compute_sql_completions("SELECT * FROM users JOIN orders ON", Some(&catalog), &cols, "");
        assert!(
            join_items.iter().any(|c| c.kind == "JOIN" && c.label.contains("user_id")),
            "expected smart JOIN suggestion, got {join_items:?}"
        );

        let kw_items = compute_sql_completions("SEL", Some(&catalog), &cols, "SEL");
        assert!(kw_items.iter().any(|c| c.label == "SELECT"));
        assert_eq!(trailing_identifier("SELECT * FROM users"), "users");
    }

    #[test]
    fn result_table_delegate_filters_sorts_and_detects_duplicate_columns() {
        let mut delegate = SqlResultTableDelegate::empty(ThemeTokens::light());
        let res = SqlResult {
            columns: vec![
                ResultColumn {
                    key: "c0".into(),
                    label: "id".into(),
                    type_name: Some("INT".into()),
                    nullable: false,
                    source_table: Some("users".into()),
                    source_column: Some("id".into()),
                    editable: true,
                },
                ResultColumn {
                    key: "c1".into(),
                    label: "name".into(),
                    type_name: Some("TEXT".into()),
                    nullable: true,
                    source_table: Some("users".into()),
                    source_column: Some("name".into()),
                    editable: true,
                },
            ],
            rows: vec![
                vec![CellValue::Int(2), CellValue::String("Bob".into())],
                vec![CellValue::Int(1), CellValue::String("Alice".into())],
                vec![CellValue::Int(3), CellValue::Null],
            ],
            row_locators: vec![None, None, None],
            affected_rows: 0,
            elapsed_ms: 5,
            has_more: false,
            offset: 0,
            page_size: 500,
            pageable: true,
            editable: true,
            edit_schema: None,
            edit_table: Some("users".into()),
            warnings: Vec::new(),
            compilation_errors: Vec::new(),
        };
        delegate.load(&res, ThemeTokens::light());
        assert_eq!(delegate.visible_indices.len(), 3);
        assert!(!delegate.has_duplicate_column_names());

        delegate.filter_text = "ali".into();
        delegate.rebuild_visible();
        assert_eq!(delegate.visible_indices, vec![1]);

        delegate.filter_text.clear();
        delegate.sort_col = Some((0, mdd_core::SortDirection::Asc));
        delegate.rebuild_visible();
        assert_eq!(delegate.visible_indices, vec![1, 0, 2]);
    }

    #[test]
    fn completion_replaces_prefix_without_duplication_and_extracts_tables() {
        let kw = CompletionItem {
            label: "SELECT".into(),
            insert_text: "SELECT".into(),
            kind: "KW",
            detail: None,
        };
        let (next, cur) = apply_completion_to_text("SEL", 3, &kw);
        assert_eq!(next, "SELECT");
        assert_eq!(cur, 6);

        let (mid, mid_cur) = apply_completion_to_text("SELECT us FROM users", 9, &CompletionItem {
            label: "user_id".into(),
            insert_text: "user_id".into(),
            kind: "COL",
            detail: None,
        });
        assert_eq!(mid, "SELECT user_id FROM users");
        assert_eq!(mid_cur, 14);

        let join_item = CompletionItem {
            label: "orders.user_id = users.id".into(),
            insert_text: " orders.user_id = users.id".into(),
            kind: "JOIN",
            detail: None,
        };
        let (joined, _) = apply_completion_to_text(
            "SELECT * FROM users JOIN orders ON",
            34,
            &join_item,
        );
        assert_eq!(joined, "SELECT * FROM users JOIN orders ON orders.user_id = users.id");

        let tbls = extract_referenced_tables(
            "SELECT * FROM public.\"users\" u LEFT JOIN `orders` o ON o.user_id = u.id",
        );
        assert_eq!(tbls, vec!["users".to_string(), "orders".to_string()]);
    }

    #[test]
    fn pushdown_query_active_cell_and_inline_edit_helpers() {
        let mut delegate = SqlResultTableDelegate::empty(ThemeTokens::light());
        let res = SqlResult {
            columns: vec![
                ResultColumn {
                    key: "c0".into(),
                    label: "id".into(),
                    type_name: Some("INT".into()),
                    nullable: false,
                    source_table: Some("users".into()),
                    source_column: Some("id".into()),
                    editable: true,
                },
                ResultColumn {
                    key: "c1".into(),
                    label: "name".into(),
                    type_name: Some("TEXT".into()),
                    nullable: true,
                    source_table: Some("users".into()),
                    source_column: Some("name".into()),
                    editable: true,
                },
            ],
            rows: vec![vec![CellValue::Int(1), CellValue::String("Alice".into())]],
            row_locators: vec![Some("pk:1".into())],
            affected_rows: 0,
            elapsed_ms: 2,
            has_more: true,
            offset: 0,
            page_size: 500,
            pageable: true,
            editable: true,
            edit_schema: None,
            edit_table: Some("users".into()),
            warnings: Vec::new(),
            compilation_errors: Vec::new(),
        };
        delegate.load(&res, ThemeTokens::light());
        assert!(delegate.can_pushdown());
        assert!(delegate.can_edit_cell(0, 1));

        delegate.active_cell = Some((0, 2)); // table col 2 -> data col 1 ("name")
        assert_eq!(delegate.active_data_col_for_row(0), 1);

        delegate.filter_text = "ali".into();
        delegate.sort_col = Some((1, mdd_core::SortDirection::Desc));
        let q = delegate.build_pushdown_query();
        assert_eq!(q.filters.len(), 2);
        assert_eq!(q.sorts.len(), 1);
        assert_eq!(q.sorts[0].column, "name");
        assert_eq!(q.sorts[0].direction, mdd_core::SortDirection::Desc);

        assert_eq!(
            parse_edited_cell_value("42", Some(&CellValue::Int(1))),
            CellValue::Int(42)
        );
        assert_eq!(
            parse_edited_cell_value("false", Some(&CellValue::Bool(true))),
            CellValue::Bool(false)
        );
        assert_eq!(
            parse_edited_cell_value("Bob", Some(&CellValue::String("Alice".into()))),
            CellValue::String("Bob".into())
        );
    }
}
