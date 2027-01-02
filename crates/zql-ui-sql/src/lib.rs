//! GPUI SQL Workbench views: dialect-aware incremental SQL editor with metadata autocomplete & diagnostics,
//! virtualized results grid with pushdown paging/sort/filter & inline edit,
//! EXPLAIN insights, Command Console,
//! parameter & 6-format export modals, and History/Snippet/Large-File drawers.

pub mod command_console;
pub mod drawers;
pub mod editor;
pub mod explain;
pub mod export_modal;
pub mod i18n;
pub mod params_modal;
pub mod result_grid;
pub mod style;
pub mod workspace;

pub use command_console::{CommandConsoleView, CommandOnError, ConsoleLogEntry};
pub use drawers::{
    HistoryDrawerTab, InsertSqlCallback, LoadSqlCallback, SqlFileCancelHook, SqlFileCancelTarget,
    SqlFileExecutionDrawer, SqlFileSubmitHook, SqlFileSubmitRequest, SqlHistoryDrawer,
    SqlSnippetDrawer,
};
pub use editor::{
    CompletionItem, FormatSqlTarget, ReferencedTable, SqlEditorView, byte_offset_to_lsp_position,
    compute_sql_completions_rich, dialect_sql_functions, extract_referenced_table_refs,
    format_sql_for_selection_or_cursor_with_options, format_sql_for_selection_with_options,
    identifier_at_cursor, statement_at_cursor, trailing_identifier,
};
pub use explain::ExplainInsightsView;
pub use export_modal::{
    SqlExportModal, SqlExportScope, cell_value_looks_truncated, result_has_truncated_cells,
};
pub use gpui_kit;
pub use params_modal::{ParamSubmitCallback, ParamValueType, SqlParameterModal};
pub use result_grid::{
    EditCellCallback, ExportCallback, PageCallback, PaneModeCallback, PushdownChangeCallback,
    ResultCommitPreviewState, ResultGridView, ResultSubTab, RetryCallback, SqlResultTableDelegate,
    StageEditOutcome, ViewCellCallback, cell_matches_filter_rule, parse_edited_cell_value,
};
pub use workspace::{ResultsPaneMode, SqlWorkspaceView};
pub use zql_client;
pub use zql_core;
pub use zql_dialects;
pub use zql_ui_shell;

#[cfg(all(test, not(target_family = "wasm")))]
pub(crate) mod test_support {
    use std::sync::Arc;
    use zql_client::WorkbenchClient;
    use zql_client_local::LocalWorkbenchClient;
    use zql_ops::AppServices;
    use zql_store::Store;

    pub(crate) fn client_from_store_with_handle(
        store: Arc<Store>,
        handle: tokio::runtime::Handle,
    ) -> (Arc<AppServices>, Arc<dyn WorkbenchClient>) {
        let services = AppServices::from_store(store);
        let client: Arc<dyn WorkbenchClient> =
            Arc::new(LocalWorkbenchClient::with_handle(services.clone(), handle));
        (services, client)
    }

    pub(crate) fn client_from_store(
        store: Arc<Store>,
    ) -> (Arc<AppServices>, Arc<dyn WorkbenchClient>) {
        let services = AppServices::from_store(store);
        let client: Arc<dyn WorkbenchClient> =
            Arc::new(LocalWorkbenchClient::new(services.clone()));
        (services, client)
    }
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::*;
    use zql_core::{CellRows, CellValue, ResultColumn, SqlResult, join_inference::JoinColumn};
    use zql_ui_shell::{CatalogObjectItem, SchemaCatalog, ThemeTokens};

    #[test]
    fn param_value_type_parsing_and_null() {
        assert_eq!(ParamValueType::Int.parse("42", false), CellValue::Int(42));
        assert_eq!(
            ParamValueType::Float.parse("3.5", false),
            CellValue::Float(3.5)
        );
        assert_eq!(
            ParamValueType::Bool.parse("true", false),
            CellValue::Bool(true)
        );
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

        let empty_pks = std::collections::HashMap::new();
        let join_items = compute_sql_completions_rich(
            "SELECT * FROM users JOIN orders ON",
            Some(&catalog),
            &cols,
            &empty_pks,
            &[],
            zql_core::DbType::PostgreSql,
            "",
        );
        assert!(
            join_items
                .iter()
                .any(|c| c.kind == "JOIN" && c.label.contains("user_id")),
            "expected smart JOIN suggestion, got {join_items:?}"
        );

        let kw_items = compute_sql_completions_rich(
            "SEL",
            Some(&catalog),
            &cols,
            &empty_pks,
            &[],
            zql_core::DbType::PostgreSql,
            "SEL",
        );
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
                    remarks: None,
                },
                ResultColumn {
                    key: "c1".into(),
                    label: "name".into(),
                    type_name: Some("TEXT".into()),
                    nullable: true,
                    source_table: Some("users".into()),
                    source_column: Some("name".into()),
                    editable: true,
                    remarks: None,
                },
            ],
            rows: CellRows::from(vec![
                vec![CellValue::Int(2), CellValue::String("Bob".into())],
                vec![CellValue::Int(1), CellValue::String("Alice".into())],
                vec![CellValue::Int(3), CellValue::Null],
            ]),
            row_locators: vec![None, None, None],
            edit_pk_columns: Vec::new(),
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
            binary_cells: None,
        };
        delegate.load(&res, ThemeTokens::light());
        assert_eq!(delegate.visible_indices.len(), 3);
        assert!(!delegate.has_duplicate_column_names());

        delegate.filter_text = "ali".into();
        delegate.rebuild_visible();
        assert_eq!(delegate.visible_indices, vec![1]);

        delegate.filter_text.clear();
        delegate.sort_col = Some((0, zql_core::SortDirection::Asc));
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
        let (next, cur) = editor::apply_completion_to_text("SEL", 3, &kw);
        assert_eq!(next, "SELECT");
        assert_eq!(cur, 6);

        let (mid, mid_cur) = editor::apply_completion_to_text(
            "SELECT us FROM users",
            9,
            &CompletionItem {
                label: "user_id".into(),
                insert_text: "user_id".into(),
                kind: "COL",
                detail: None,
            },
        );
        assert_eq!(mid, "SELECT user_id FROM users");
        assert_eq!(mid_cur, 14);

        let join_item = CompletionItem {
            label: "orders.user_id = users.id".into(),
            insert_text: " orders.user_id = users.id".into(),
            kind: "JOIN",
            detail: None,
        };
        let (joined, _) =
            editor::apply_completion_to_text("SELECT * FROM users JOIN orders ON", 34, &join_item);
        assert_eq!(
            joined,
            "SELECT * FROM users JOIN orders ON orders.user_id = users.id"
        );

        let tbls: Vec<String> = extract_referenced_table_refs(
            "SELECT * FROM public.\"users\" u LEFT JOIN `orders` o ON o.user_id = u.id",
        )
        .into_iter()
        .map(|r| r.table)
        .collect();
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
                    remarks: None,
                },
                ResultColumn {
                    key: "c1".into(),
                    label: "name".into(),
                    type_name: Some("TEXT".into()),
                    nullable: true,
                    source_table: Some("users".into()),
                    source_column: Some("name".into()),
                    editable: true,
                    remarks: None,
                },
            ],
            rows: CellRows::from(vec![vec![
                CellValue::Int(1),
                CellValue::String("Alice".into()),
            ]]),
            row_locators: vec![Some("pk:1".into())],
            edit_pk_columns: Vec::new(),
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
            binary_cells: None,
        };
        delegate.load(&res, ThemeTokens::light());
        assert!(delegate.can_pushdown());
        assert!(delegate.can_edit_cell(0, 1));

        delegate.active_cell = Some((0, 2)); // table col 2 -> data col 1 ("name")
        assert_eq!(delegate.active_data_col_for_row(0), 1);

        delegate.filter_text = "ali".into();
        delegate.sort_col = Some((1, zql_core::SortDirection::Desc));
        let q = delegate.build_pushdown_query();
        assert_eq!(q.filters.len(), 2);
        assert_eq!(q.sorts.len(), 1);
        assert_eq!(q.sorts[0].column, "name");
        assert_eq!(q.sorts[0].direction, zql_core::SortDirection::Desc);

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

    #[test]
    fn result_column_filters_evaluate_locally_and_push_down_as_table_query() {
        use zql_core::{FilterLogic, FilterOperator, TableFilterRule};

        let mut delegate = SqlResultTableDelegate::empty(ThemeTokens::light());
        let res = SqlResult {
            columns: vec![
                ResultColumn {
                    key: "c0".into(),
                    label: "age".into(),
                    type_name: Some("INT".into()),
                    nullable: false,
                    source_table: Some("users".into()),
                    source_column: Some("age".into()),
                    editable: true,
                    remarks: None,
                },
                ResultColumn {
                    key: "c1".into(),
                    label: "email".into(),
                    type_name: Some("TEXT".into()),
                    nullable: true,
                    source_table: Some("users".into()),
                    source_column: Some("email".into()),
                    editable: true,
                    remarks: None,
                },
            ],
            rows: CellRows::from(vec![
                vec![
                    CellValue::Int(18),
                    CellValue::String("a@example.com".into()),
                ],
                vec![CellValue::Int(30), CellValue::Null],
                vec![CellValue::Int(45), CellValue::String("boss@corp.io".into())],
            ]),
            row_locators: vec![None, None, None],
            edit_pk_columns: Vec::new(),
            affected_rows: 0,
            elapsed_ms: 1,
            has_more: false,
            offset: 0,
            page_size: 500,
            pageable: true,
            editable: false,
            edit_schema: None,
            edit_table: None,
            warnings: vec![],
            compilation_errors: vec![],
            binary_cells: None,
        };
        delegate.load(&res, ThemeTokens::light());

        delegate.column_filter_logic = FilterLogic::And;
        delegate.column_filters = vec![
            TableFilterRule {
                column: "age".into(),
                operator: FilterOperator::Gt,
                value: Some("20".into()),
                second_value: None,
                values: vec![],
            },
            TableFilterRule {
                column: "email".into(),
                operator: FilterOperator::IsNotNull,
                value: None,
                second_value: None,
                values: vec![],
            },
        ];
        delegate.rebuild_visible();
        assert_eq!(delegate.visible_indices, vec![2]);

        let q = delegate.build_pushdown_query();
        assert_eq!(q.filter_logic, FilterLogic::And);
        assert_eq!(q.filters.len(), 2);
        assert_eq!(q.filters[0].operator, FilterOperator::Gt);
        assert_eq!(q.filters[1].operator, FilterOperator::IsNotNull);

        assert!(cell_matches_filter_rule(
            &CellValue::Null,
            &TableFilterRule {
                column: "email".into(),
                operator: FilterOperator::IsNull,
                value: None,
                second_value: None,
                values: vec![],
            }
        ));
    }

    #[test]
    fn format_sql_for_selection_formats_only_selected_fragment_and_falls_back_to_whole() {
        let doc = "select 1;\n\nselect id, name from users where active = 1;";
        let second_start = doc.find("select id").unwrap();
        let default_opts = zql_core::SqlFormatOptions::default();
        let target = format_sql_for_selection_with_options(
            doc,
            second_start,
            doc.len(),
            zql_core::DbType::MySql,
            &default_opts,
        );
        match target {
            FormatSqlTarget::Selection {
                start,
                end,
                replacement,
            } => {
                assert_eq!(start, second_start);
                assert_eq!(end, doc.len());
                let mut patched = doc.to_string();
                patched.replace_range(start..end, &replacement);
                // First unselected statement must remain completely untouched
                assert!(patched.starts_with("select 1;\n\n"));
                assert!(patched.contains("SELECT"));
                assert!(patched.contains("FROM users"));
            }
            FormatSqlTarget::Whole(_) => panic!("expected Selection formatting"),
        }

        // Empty or whitespace-only selection falls back to formatting the whole document
        assert!(matches!(
            format_sql_for_selection_with_options(
                doc,
                0,
                0,
                zql_core::DbType::MySql,
                &default_opts
            ),
            FormatSqlTarget::Whole(_)
        ));
        assert!(matches!(
            format_sql_for_selection_with_options(
                doc,
                9,
                11,
                zql_core::DbType::MySql,
                &default_opts
            ),
            FormatSqlTarget::Whole(_)
        ));
    }

    #[test]
    fn completion_preserves_distinct_schema_object_kinds_for_semantic_badges() {
        use zql_core::SchemaObjectKind;
        let mut catalog = SchemaCatalog::default();
        catalog.views.push(CatalogObjectItem {
            connection_id: 1,
            schema: Some("public".into()),
            name: "v_active_users".into(),
            object_type: "VIEW".into(),
            kind: Some(SchemaObjectKind::View),
            comment: None,
        });
        catalog.sequences.push(CatalogObjectItem {
            connection_id: 1,
            schema: Some("public".into()),
            name: "seq_order_id".into(),
            object_type: "SEQUENCE".into(),
            kind: Some(SchemaObjectKind::Sequence),
            comment: None,
        });
        let empty_pks = std::collections::HashMap::new();
        let items = compute_sql_completions_rich(
            "SELECT ",
            Some(&catalog),
            &[],
            &empty_pks,
            &[],
            zql_core::DbType::PostgreSql,
            "",
        );
        assert!(
            items
                .iter()
                .any(|i| i.label == "v_active_users" && i.kind == "VIEW")
        );
        assert!(
            items
                .iter()
                .any(|i| i.label == "seq_order_id" && i.kind == "SEQ")
        );
    }

    /// 端到端无头渲染回归：验证收口至 `zql-ui-shell` 规范原语后的浮层壳（`ModalShell` / `DrawerShell` /
    /// `render_export_modal` + `Select`/`Switch` / `render_conflict_modal`）与 `ResultGridView` 列筛选
    /// `Select` + `SegmentedControl` 在真实 GPUI 帧渲染中零 panic、无借用冲突且正确挂载。
    #[gpui_kit::test]
    fn unified_modals_drawers_and_result_grid_render_cleanly(cx: &mut gpui_kit::TestAppContext) {
        use crate::export_modal::SqlExportContext;
        use crate::result_grid::ResultConflictState;
        use gpui_kit::{AppContext as _, base::Root, px, size, test::TestWindowExt as _};
        use std::collections::HashMap;
        use std::sync::Arc;
        use zql_client::WorkbenchClient;
        use zql_ui_shell::{AppState, DocumentTabId, NoopWorkbenchClient};

        cx.update(gpui_kit::init);
        cx.update(zql_ui_shell::register_keybindings);

        let client: Arc<dyn WorkbenchClient> = Arc::new(NoopWorkbenchClient);

        let sample_result = SqlResult {
            columns: vec![
                ResultColumn {
                    key: "c0".into(),
                    label: "id".into(),
                    type_name: Some("INT".into()),
                    nullable: false,
                    source_table: Some("users".into()),
                    source_column: Some("id".into()),
                    editable: false,
                    remarks: None,
                },
                ResultColumn {
                    key: "c1".into(),
                    label: "name".into(),
                    type_name: Some("VARCHAR".into()),
                    nullable: true,
                    source_table: Some("users".into()),
                    source_column: Some("name".into()),
                    editable: true,
                    remarks: None,
                },
            ],
            rows: CellRows::from(vec![
                vec![CellValue::Int(1), CellValue::String("Alice".into())],
                vec![CellValue::Int(2), CellValue::Null],
            ]),
            row_locators: vec![Some("pk:1".into()), Some("pk:2".into())],
            edit_pk_columns: Vec::new(),
            affected_rows: 0,
            elapsed_ms: 4,
            has_more: false,
            offset: 0,
            page_size: 200,
            pageable: true,
            editable: true,
            edit_schema: Some("main".into()),
            edit_table: Some("users".into()),
            warnings: Vec::new(),
            compilation_errors: Vec::new(),
            binary_cells: None,
        };

        let mut ws_slot = None;
        let mut state_slot = None;
        let window = cx.open_window(size(px(1100.), px(720.)), |window, cx| {
            let state = cx.new(|_| AppState::new_noop());
            let tab_id = state.update(cx, |s, cx| {
                s.open_new_sql_tab(
                    1,
                    Some("main".into()),
                    None,
                    Some("SELECT * FROM users".into()),
                    cx,
                )
            });
            let ws = cx.new(|cx| {
                SqlWorkspaceView::new(
                    tab_id,
                    1,
                    Some("main".into()),
                    Some("SELECT * FROM users".into()),
                    client.clone(),
                    state.clone(),
                    window,
                    cx,
                )
            });
            state_slot = Some(state);
            ws_slot = Some(ws.clone());
            Root::new(ws, window, cx)
        });
        let ws = ws_slot.unwrap();
        let state = state_slot.unwrap();

        // 1. Load results + narrow-screen toolbar (< 1200px) + open column filter builder (Select + SegmentedControl) + conflict modal
        cx.update_window(window.into(), |_, window, cx| {
            window.activate_window();
            let results_ent = ws.read(cx).results.clone();
            results_ent.update(cx, |rg, cx| {
                rg.set_single_result(1, Some("main".into()), sample_result.clone(), cx);
            });
            window.render_frame(cx);
            // Toggle column filter builder via real icon button to exercise live Select + SegmentedControl
            window.click("res-toggle-col-filters", cx);
            window.render_frame(cx);
            results_ent.update(cx, |rg, cx| {
                rg.conflict_modal = Some(ResultConflictState {
                    message: "检测到其他会话已更新该行".into(),
                    columns: vec!["id".into(), "name".into()],
                    original: HashMap::from([
                        ("id".into(), CellValue::Int(1)),
                        ("name".into(), CellValue::String("Alice".into())),
                    ]),
                    mine: HashMap::from([
                        ("id".into(), CellValue::Int(1)),
                        ("name".into(), CellValue::String("Alicia".into())),
                    ]),
                    latest: Some(HashMap::from([
                        ("id".into(), CellValue::Int(1)),
                        ("name".into(), CellValue::String("Bob".into())),
                    ])),
                });
                cx.notify();
            });
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();

        // 2. Open Export Modal (`render_export_modal` + `Select` + `Switch`), Parameter Modal (`ModalShell`), and all 3 Drawers (`DrawerShell` + `SegmentedControl`)
        cx.update_window(window.into(), |_, window, cx| {
            let results_ent = ws.read(cx).results.clone();
            results_ent.update(cx, |rg, cx| {
                rg.conflict_modal = None;
                cx.notify();
            });
            let param_modal = cx.new(|cx| SqlParameterModal::new(state.clone(), cx));
            param_modal.update(cx, |m, cx| {
                m.open_for_params(&["uid".into()], &HashMap::new(), |_, _, _| {}, window, cx);
            });
            ws.update(cx, |w, cx| {
                w.param_modal = Some(param_modal);
                w.open_history(window, cx);
                w.open_snippets(window, cx);
                w.open_files(window, cx);
            });
            window.render_frame(cx);

            // Also verify SqlExportModal directly with selected rows + format/scope Selects + BOM Switch
            let exp = cx.new(|cx| SqlExportModal::new(client.clone(), state.clone(), window, cx));
            exp.update(cx, |m, cx| {
                m.open_for(
                    SqlExportContext {
                        connection_id: 1,
                        schema_name: Some("main".into()),
                        sql: "SELECT * FROM users".into(),
                        params: HashMap::new(),
                        result: Arc::new(sample_result.clone()),
                        selected_rows: vec![vec![
                            CellValue::Int(1),
                            CellValue::String("Alice".into()),
                        ]],
                    },
                    window,
                    cx,
                );
            });
            ws.update(cx, |w, cx| {
                w.export_modal = Some(exp);
                cx.notify();
            });
            window.render_frame(cx);

            // Exercise live trilingual hot-switching (`LanguageChanged`) across all unified Select/Modal/Drawer views
            for pref in [
                zql_core::i18n::LanguagePreference::En,
                zql_core::i18n::LanguagePreference::ZhTw,
                zql_core::i18n::LanguagePreference::ZhCn,
            ] {
                state.update(cx, |s, cx| s.set_language_preference(pref, cx));
                window.render_frame(cx);
            }
            window.remove_window();
        })
        .unwrap();
        cx.run_until_parked();

        // 3. Also verify CommandConsoleView narrow toolbar (`workspace_toolbar` + `SegmentedControl::sm()` + `zql_tool_button`)
        let cmd_window = cx.open_window(size(px(1100.), px(640.)), |window, cx| {
            let state = cx.new(|_| AppState::new_noop());
            let cmd = cx.new(|cx| {
                CommandConsoleView::new(
                    DocumentTabId::CommandWindow("cmd-unify".into()),
                    1,
                    Some("main".into()),
                    Some("SELECT 1;".into()),
                    client.clone(),
                    state,
                    window,
                    cx,
                )
            });
            Root::new(cmd, window, cx)
        });
        cx.update_window(cmd_window.into(), |_, window, cx| {
            window.activate_window();
            window.render_frame(cx);
            window.remove_window();
        })
        .unwrap();
        cx.run_until_parked();
    }

    #[test]
    fn production_source_guard_forbids_native_only_apis() {
        let src_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let forbidden = [
            "zql_engine",
            "zql_store",
            "EngineHub",
            "tokio::",
            "std::fs",
            "std::time::Instant",
            "prompt_for_",
            "CryptoService",
        ];
        fn visit(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    visit(&path, out);
                } else if path.extension().and_then(|s| s.to_str()) == Some("rs") {
                    out.push(path);
                }
            }
        }
        let mut files = Vec::new();
        visit(&src_dir, &mut files);
        for file in files {
            if file
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n == "interaction_tests.rs")
            {
                continue;
            }
            let text = std::fs::read_to_string(&file).unwrap();
            let mut in_test_section = false;
            for (idx, line) in text.lines().enumerate() {
                let trimmed = line.trim();
                if trimmed.starts_with("#[cfg(") && trimmed.contains("test") {
                    in_test_section = true;
                }
                if in_test_section {
                    continue;
                }
                let code = trimmed.split("//").next().unwrap_or("");
                for needle in forbidden {
                    assert!(
                        !code.contains(needle),
                        "forbidden native-only token `{needle}` found in production code at {}:{}",
                        file.display(),
                        idx + 1
                    );
                }
            }
        }
    }
}
