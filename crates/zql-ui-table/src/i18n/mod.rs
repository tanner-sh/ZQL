//! Modular trilingual (`zh-CN` / `zh-TW` / `en`) internationalization dictionaries and typed
//! formatters for `zql-ui-table`.

pub mod common;
pub mod editable_table;
pub mod lifecycle;
pub mod object_detail;
pub mod query_builder;
pub mod routine_invoke;
pub mod schema_objects;
pub mod table_designer;
pub mod table_workspace;

pub use common::CommonMsg;
pub use editable_table::EditableTableMsg;
pub use lifecycle::LifecycleMsg;
pub use object_detail::ObjectDetailMsg;
pub use query_builder::QueryBuilderMsg;
pub use routine_invoke::RoutineInvokeMsg;
pub use schema_objects::SchemaObjectMsg;
pub use table_designer::TableDesignerMsg;
pub use table_workspace::TableWorkspaceMsg;

#[cfg(test)]
mod tests {
    use super::*;
    use zql_core::i18n::{Locale, assert_messages_valid, contains_cjk};

    #[test]
    fn all_table_dictionaries_pass_trilingual_validation() {
        assert_messages_valid(CommonMsg::ALL, CommonMsg::get);
        assert_messages_valid(LifecycleMsg::ALL, LifecycleMsg::get);
        assert_messages_valid(QueryBuilderMsg::ALL, QueryBuilderMsg::get);
        assert_messages_valid(RoutineInvokeMsg::ALL, RoutineInvokeMsg::get);
        assert_messages_valid(SchemaObjectMsg::ALL, SchemaObjectMsg::get);
        assert_messages_valid(TableDesignerMsg::ALL, TableDesignerMsg::get);
        assert_messages_valid(ObjectDetailMsg::ALL, ObjectDetailMsg::get);
        assert_messages_valid(EditableTableMsg::ALL, EditableTableMsg::get);
        assert_messages_valid(TableWorkspaceMsg::ALL, TableWorkspaceMsg::get);
    }

    #[test]
    fn all_table_formatters_produce_clean_trilingual_output() {
        for &loc in Locale::ALL {
            let samples = vec![
                // lifecycle
                lifecycle::format_drop_confirm_title("orders", loc),
                lifecycle::format_drop_confirm_desc("orders", loc),
                lifecycle::format_prod_create_action("orders", loc),
                lifecycle::format_prod_rename_action("orders_v2", loc),
                lifecycle::format_prod_drop_action("orders", loc),
                lifecycle::format_completed_status("orders", loc),
                lifecycle::format_rename_title("orders", loc),
                lifecycle::format_drop_title("orders", loc),
                lifecycle::format_columns_heading(3, loc),
                lifecycle::format_indexes_heading(2, loc),
                lifecycle::format_danger_drop_heading("orders", loc),
                lifecycle::format_ddl_preview_heading(1, loc),
                lifecycle::format_ddl_preview_heading(4, loc),
                // query_builder
                query_builder::format_filter_section_title(2, loc),
                query_builder::format_sort_section_title(1, loc),
                // routine_invoke
                routine_invoke::format_prod_invoke_action("Procedure", "sp_demo", loc),
                routine_invoke::format_invoke_done_status("sp_demo", 42, loc),
                routine_invoke::format_cmd_window_title("sp_demo", loc),
                routine_invoke::format_dispatched_bg_status("sp_demo", loc),
                routine_invoke::format_invoke_done_badge(42, loc),
                routine_invoke::format_warnings_heading(2, loc),
                routine_invoke::format_result_set_tab(1, loc),
                routine_invoke::format_console_output_heading(3, loc),
                routine_invoke::format_modal_title("Function", "fn_calc", loc),
                routine_invoke::format_param_list_heading(2, loc),
                routine_invoke::format_result_set_truncated(200, 500, loc),
                routine_invoke::format_timeout_bg_hint("timed out", loc),
                routine_invoke::format_param_type_err("p_id", "INT", "abc", loc),
                // schema_objects
                schema_objects::format_create_replace_title("View", loc),
                schema_objects::format_drop_kind_title("View", loc),
                schema_objects::format_drop_kind_menu("View", loc),
                schema_objects::format_drop_confirm_title("v_active", loc),
                schema_objects::format_drop_confirm_desc("v_active", loc),
                schema_objects::format_exec_success_status("v_active", loc),
                schema_objects::format_exec_with_errors_status("p_calc", 1, loc),
                schema_objects::format_exec_with_errors_status("p_calc", 3, loc),
                schema_objects::format_preview_modal_title("Drop View", 1, loc),
                schema_objects::format_preview_modal_title("Drop View", 2, loc),
                schema_objects::format_empty_kind_list("View", loc),
                schema_objects::format_sub_tab_params(2, loc),
                schema_objects::format_sub_tab_deps(4, loc),
                schema_objects::format_diag_heading(1, loc),
                schema_objects::format_diag_heading(5, loc),
                schema_objects::format_diag_line_col(12, 8, loc),
                // table_designer
                table_designer::format_diff_alter_col_old("age INT", loc),
                table_designer::format_diff_alter_col_new("age BIGINT", loc),
                table_designer::format_diff_idx_old("idx_a (a)", loc),
                table_designer::format_diff_idx_new("idx_a (a, b)", loc),
                table_designer::format_prod_alter_action("orders", loc),
                table_designer::format_executed_ddl_status(1, loc),
                table_designer::format_executed_ddl_status(3, loc),
                table_designer::format_sub_tab_columns(5, loc),
                table_designer::format_sub_tab_indexes(2, loc),
                table_designer::format_sub_tab_constraints(3, loc),
                table_designer::format_sub_tab_diff(2, loc),
                table_designer::format_pk_columns("id, tenant_id", loc),
                table_designer::format_nn_count(1, loc),
                table_designer::format_nn_count(4, loc),
                table_designer::format_uq_count(1, loc),
                table_designer::format_uq_count(3, loc),
                table_designer::format_outbound_fk_heading(2, loc),
                table_designer::format_diff_added_badge(2, loc),
                table_designer::format_diff_removed_badge(1, loc),
                table_designer::format_target_ddl_heading("PostgreSQL", 1, loc),
                table_designer::format_target_ddl_heading("PostgreSQL", 3, loc),
                table_designer::format_no_inline_comments_badge("SQLite", loc),
                // object_detail
                object_detail::format_tab_with_count("Columns", 6),
                object_detail::format_prod_mysql_props_action("orders", loc),
                object_detail::format_mysql_props_updated_status("orders", loc),
                object_detail::format_structure_tab_title("orders", loc),
                object_detail::format_oracle_partition_count(1, loc),
                object_detail::format_oracle_partition_count(8, loc),
                object_detail::format_oracle_partition_list_heading(4, loc),
                object_detail::format_outbound_fk_heading(2, loc),
                object_detail::format_inbound_fk_heading(1, loc),
                object_detail::format_ddl_line_count(1, loc),
                object_detail::format_ddl_line_count(42, loc),
                object_detail::format_summary_counts(1, 1, 1, loc),
                object_detail::format_summary_counts(8, 3, 2, loc),
                // editable_table
                editable_table::format_row_col_validation_err(1, "age", "invalid", loc),
                editable_table::format_insert_row_col_validation_err(2, "age", "invalid", loc),
                editable_table::format_update_row_col_validation_err(3, "age", "invalid", loc),
                editable_table::format_col_not_null_err("email", loc),
                editable_table::format_col_int_err("age", "INT", "abc", loc),
                editable_table::format_col_num_err("price", "DECIMAL", "nan", loc),
                editable_table::format_col_bool_err("active", "BOOL", "maybe", loc),
                editable_table::format_col_json_err("meta", "JSONB", loc),
                editable_table::format_col_date_err("born_on", "DATE", loc),
                editable_table::format_col_datetime_err("created_at", "TIMESTAMP", loc),
                editable_table::format_col_int_parse_err("age", "INT", "abc", loc),
                editable_table::format_col_num_parse_err("price", "DECIMAL", "nan", loc),
                editable_table::format_col_bool_parse_err("active", "BOOL", "maybe", loc),
                editable_table::format_csv_header_err("eof", loc),
                editable_table::format_csv_row_err("malformed", loc),
                editable_table::format_json_parse_err("syntax", loc),
                editable_table::format_fk_jump_menu("users", "id", loc),
                editable_table::format_batch_selected_count(1, loc),
                editable_table::format_batch_selected_count(5, loc),
                editable_table::format_cell_modal_title("payload", 4, loc),
                editable_table::format_cell_json_err("EOF", loc),
                editable_table::format_validation_banner(1, 2, "invalid", loc),
                editable_table::format_validation_banner(3, 2, "invalid", loc),
                editable_table::format_col_uint_err("uid", "BIGINT UNSIGNED", "-1", loc),
                editable_table::format_col_uint_parse_err("uid", "UINT64", "abc", loc),
                editable_table::format_col_non_char_empty_err("age", "INTEGER", loc),
                editable_table::format_batch_limit_exceeded(1200, 1000, loc),
                editable_table::format_default_value_placeholder("CURRENT_TIMESTAMP"),
                // table_workspace
                table_workspace::format_read_file_err("/tmp/a.csv", "not found", loc),
                table_workspace::format_dock_filter_count(2, loc),
                table_workspace::format_short_filter_count(2, loc),
                table_workspace::format_commit_count(3, loc),
                table_workspace::format_discard_prompt_title("orders", loc),
                table_workspace::format_loaded_page_status("orders", 1, 1, 12, loc),
                table_workspace::format_loaded_page_status("orders", 2, 100, 24, loc),
                table_workspace::format_commit_refresh_failed("timeout", loc),
                table_workspace::format_table_data_error_source("orders", loc),
                table_workspace::format_total_rows_status("orders", 1, loc),
                table_workspace::format_total_rows_status("orders", 4200, loc),
                table_workspace::format_validation_blocked_status(2, "invalid", 1, loc),
                table_workspace::format_validation_blocked_status(2, "invalid", 4, loc),
                table_workspace::format_prod_commit_action("orders", loc),
                table_workspace::format_prod_commit_detail("orders", 1, 2, 3, loc),
                table_workspace::format_committed_status(1, 2, 3, 18, loc),
                table_workspace::format_commit_error_source("orders", loc),
                table_workspace::format_prod_export_action("orders", loc),
                table_workspace::format_prod_export_detail("orders", loc),
                table_workspace::format_export_truncated(1, 1, "/tmp/out.csv", loc),
                table_workspace::format_export_truncated(100, 100, "/tmp/out.csv", loc),
                table_workspace::format_export_success(1, 64, "/tmp/out.csv", loc),
                table_workspace::format_export_success(50, 2048, "/tmp/out.csv", loc),
                table_workspace::format_export_download_success(2048, "orders.csv", loc),
                table_workspace::format_export_download_truncated(Some(1000), "orders.csv", loc),
                table_workspace::format_export_download_truncated(None, "orders.csv", loc),
                table_workspace::format_import_preview_ok(1, loc),
                table_workspace::format_import_preview_ok(25, loc),
                table_workspace::format_import_staged_status(1, loc),
                table_workspace::format_import_staged_status(12, loc),
                table_workspace::format_prod_import_action("orders", loc),
                table_workspace::format_prod_import_detail("Insert", "Csv", loc),
                table_workspace::format_import_stream_done(1, 1, loc),
                table_workspace::format_import_stream_done(50, 50, loc),
                table_workspace::format_import_stream_done_with_skipped(1, 1, 1, loc),
                table_workspace::format_import_stream_done_with_skipped(10, 3, 1, loc),
                table_workspace::format_badge_insert_count(2, loc),
                table_workspace::format_badge_update_count(3, loc),
                table_workspace::format_badge_modify_count(3, loc),
                table_workspace::format_badge_delete_count(1, loc),
                table_workspace::format_badge_pending_delete_count(1, loc),
                table_workspace::format_badge_total_sql(1, loc),
                table_workspace::format_badge_total_sql(5, loc),
                table_workspace::format_export_modal_title("orders", loc),
                table_workspace::format_import_modal_title("orders", loc),
                table_workspace::format_count_recalc_label(1, loc),
                table_workspace::format_count_recalc_label(500, loc),
                table_workspace::format_page_summary(1, 1, loc),
                table_workspace::format_page_summary(2, 100, loc),
                table_workspace::format_page_size_label(100, loc),
                table_workspace::format_filtered_rows_status("orders", 1, loc),
                table_workspace::format_filtered_rows_status("orders", 42, loc),
                table_workspace::format_filtered_count_recalc_label(1, loc),
                table_workspace::format_filtered_count_recalc_label(42, loc),
                table_workspace::format_import_file_too_large("/tmp/big.csv", 120, 100, loc),
                table_workspace::format_filter_invalid_val("age", "abc", loc),
                table_workspace::format_filter_unknown_col("ghost", loc),
                table_workspace::format_prod_count_action("orders", loc),
                table_workspace::format_prod_count_detail("orders", loc),
            ];
            for s in samples {
                assert!(!s.trim().is_empty(), "empty formatted output for {loc:?}");
                if loc == Locale::En {
                    assert!(
                        !contains_cjk(&s),
                        "English formatted output contains CJK: {s:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn runtime_validators_diff_and_status_filters_respect_locale() {
        use crate::{
            editable_table::{
                StagedEditStore, parse_and_validate_inline_edit, parse_small_csv_for_staging,
                parse_small_json_for_staging, validate_cell_value,
            },
            schema_objects::ObjectStatusFilter,
            table_designer::TableDesignDraft,
        };
        use zql_core::{CellValue, ColumnInfo, DbType, ObjectDetail, i18n::with_locale};

        let int_col = ColumnInfo {
            name: "age".into(),
            type_name: "INTEGER".into(),
            column_size: None,
            decimal_digits: None,
            nullable: false,
            default_value: None,
            primary_key: false,
            auto_increment: false,
            remarks: None,
            extra: None,
            generated_expression: None,
        };

        for &loc in Locale::ALL {
            with_locale(loc, || {
                let err_null =
                    validate_cell_value(&int_col, &CellValue::Null, DbType::PostgreSql, false)
                        .unwrap_err();
                let err_int = parse_and_validate_inline_edit(
                    "bad",
                    "10",
                    &CellValue::Int(10),
                    &int_col,
                    DbType::PostgreSql,
                    false,
                )
                .unwrap_err();
                let err_json = parse_small_json_for_staging(br#"{"not":"array"}"#).unwrap_err();
                let err_csv =
                    parse_small_csv_for_staging(&vec![b'a'; 10 * 1024 * 1024 + 1]).unwrap_err();
                let status_lbl = ObjectStatusFilter::All.label_for(loc);

                let detail = ObjectDetail {
                    schema_name: Some("public".into()),
                    name: "users".into(),
                    object_type: "TABLE".into(),
                    remarks: None,
                    columns: vec![int_col.clone()],
                    primary_keys: vec![],
                    indexes: vec![],
                    foreign_keys: vec![],
                    incoming_foreign_keys: vec![],
                    structure_version: "v1".into(),
                };
                let mut draft = TableDesignDraft::from_object_detail(DbType::PostgreSql, &detail);
                draft.columns[0].type_name = "BIGINT".into();
                let diff = draft.compute_structural_diff_for(loc);
                assert_eq!(diff.len(), 2);

                let mut store = StagedEditStore::default();
                store.editable = true;
                store.columns = vec![int_col.clone()];
                store.rows = zql_core::CellRows::from(vec![vec![CellValue::Int(1)]]);
                store.row_locators = vec![None];
                store.set_cell(0, 0, CellValue::Int(2));
                let err_loc = store.to_change_batch(1, None).unwrap_err();

                for msg in [
                    err_null,
                    err_int,
                    err_json.message,
                    err_csv.message,
                    status_lbl.to_string(),
                    diff[0].1.clone(),
                    diff[1].1.clone(),
                    err_loc.message,
                ] {
                    assert!(!msg.trim().is_empty(), "empty message for {loc:?}");
                    if loc == Locale::En {
                        assert!(!contains_cjk(&msg), "English message contains CJK: {msg:?}");
                    }
                }
            });
        }
    }
}
