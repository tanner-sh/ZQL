//! Trilingual internationalization dictionaries and typed formatters for `zql-ui-sql`.
//!
//! All user-facing SQL workbench strings live under this module using compile-time exhaustive
//! [`zql_core::define_messages!`] tables (`zh-CN` / `zh-TW` / `en`) and typed plural/interpolation
//! helpers.

pub mod console;
pub mod drawers;
pub mod editor;
pub mod explain;
pub mod modals;
pub mod result_grid;
pub mod workspace;

pub use console::ConsoleMsg;
pub use drawers::DrawerMsg;
pub use editor::EditorMsg;
pub use explain::ExplainMsg;
pub use modals::{ExportMsg, ParamsMsg};
pub use result_grid::ResultGridMsg;
pub use workspace::WorkspaceMsg;

#[cfg(test)]
mod tests {
    use super::*;
    use zql_core::i18n::{Locale, assert_messages_valid, contains_cjk};

    #[test]
    fn all_sql_dictionaries_pass_trilingual_validation() {
        assert_messages_valid(WorkspaceMsg::ALL, WorkspaceMsg::get);
        assert_messages_valid(EditorMsg::ALL, EditorMsg::get);
        assert_messages_valid(ResultGridMsg::ALL, ResultGridMsg::get);
        assert_messages_valid(ExplainMsg::ALL, ExplainMsg::get);
        assert_messages_valid(ConsoleMsg::ALL, ConsoleMsg::get);
        assert_messages_valid(DrawerMsg::ALL, DrawerMsg::get);
        assert_messages_valid(ExportMsg::ALL, ExportMsg::get);
        assert_messages_valid(ParamsMsg::ALL, ParamsMsg::get);
    }

    #[test]
    fn all_sql_formatters_produce_clean_trilingual_output_with_zero_cjk_in_english() {
        for &loc in Locale::ALL {
            let samples = vec![
                // modals
                modals::format_param_placeholder("user_id", loc),
                modals::format_full_export_limit_exceeded(100_000, loc),
                modals::format_exported_rows(1, 1, "/tmp/out.csv", loc),
                modals::format_exported_rows(42, 1024, "/tmp/out.csv", loc),
                modals::format_export_failed("disk full", loc),
                modals::format_export_failed_with_code("IO_ERROR", "denied", loc),
                modals::format_full_export_done(1, "/tmp/full.csv", loc),
                modals::format_full_export_done(500, "/tmp/full.csv", loc),
                modals::format_task_exception("cancelled", loc),
                modals::format_scope_selected_rows(1, loc),
                modals::format_scope_selected_rows(8, loc),
                modals::format_footer_selected_rows(1, loc),
                modals::format_footer_selected_rows(8, loc),
                modals::format_footer_loaded_batch(1, loc),
                modals::format_footer_loaded_batch(50, loc),
                // explain
                explain::format_operator_steps(1, loc),
                explain::format_operator_steps(6, loc),
                explain::format_full_table_scans(1, loc),
                explain::format_full_table_scans(3, loc),
                explain::format_peak_cost(1850.5, loc),
                explain::format_analysis_elapsed(12, loc),
                // console
                console::format_dock_line_badge(7, loc),
                console::format_stmt_success_summary(1, 0, loc),
                console::format_stmt_success_summary(12, 3, loc),
                console::format_confirm_stmt_action(2, loc),
                console::format_task_exception("timeout", loc),
                console::format_console_finished(4, 1, loc),
                console::format_located_line_badge(15, loc),
                console::format_jump_line_range(10, 14, loc),
                // editor
                editor::format_dialect_function("PostgreSQL", loc),
                editor::format_unknown_object_diagnostic("ghost_tbl", loc),
                editor::format_object_structure_tab_title("orders", loc),
                editor::format_tab_conn_tooltip("prod-pg", "PostgreSQL", " · PROD", true, loc),
                editor::format_tab_conn_tooltip("dev-pg", "PostgreSQL", "", false, loc),
                editor::format_running_elapsed(1.25, loc),
                editor::format_unknown_object_pill("ghost_tbl", 4, 2, loc),
                editor::format_delimiter_badge("GO", loc),
                // workspace
                workspace::format_script_stmt_failed(2, 10, loc),
                workspace::format_script_incomplete("CANCELLED", loc),
                workspace::format_script_status_text("OK", 3, "Autocommit", 45, loc),
                workspace::format_page_size_updated(1, loc),
                workspace::format_page_size_updated(500, loc),
                workspace::format_dock_running(2.4, loc),
                workspace::format_dock_tx_badge(1, None, loc),
                workspace::format_dock_tx_badge(3, Some(1.2), loc),
                workspace::format_query_completed_multi(2, 1, 18, loc),
                workspace::format_query_completed_multi(3, 50, 18, loc),
                workspace::format_query_completed_single(1, 5, loc),
                workspace::format_query_completed_single(20, 5, loc),
                workspace::format_exec_task_error("panic", loc),
                workspace::format_explain_failed("unsupported", loc),
                workspace::format_paging_failed("timeout", loc),
                workspace::format_begin_tx_failed("closed", loc),
                workspace::format_finish_tx_failed("closed", loc),
                workspace::format_auto_delimiter_label(";", loc),
                workspace::format_collapsed_rows(1, loc),
                workspace::format_collapsed_rows(128, loc),
                workspace::format_tx_banner_text(1, None, loc),
                workspace::format_tx_banner_text(3, Some("public"), loc),
                // drawers
                drawers::format_count_times(1, loc),
                drawers::format_count_times(5, loc),
                drawers::format_snippet_used_count(1, loc),
                drawers::format_snippet_used_count(9, loc),
                drawers::format_bg_job_submitted(42, "QUEUED", loc),
                drawers::format_exec_exception("broken pipe", loc),
                drawers::format_read_file_failed("not found", loc),
                drawers::format_read_task_exception("join error", loc),
                drawers::format_script_exec_done(1, 10, loc),
                drawers::format_script_exec_done(25, 120, loc),
                drawers::format_stream_exec_done(1, loc),
                drawers::format_stream_exec_done(600, loc),
                drawers::format_job_statements_progress(5, 10, loc),
                drawers::format_failed_lines(12, 14, "SELECT * FROM x", loc),
                drawers::format_history_load_failed("locked", loc),
                drawers::format_stream_exec_cancelled(1, loc),
                drawers::format_stream_exec_cancelled(12, loc),
                drawers::format_stream_exec_rolled_back(1, loc),
                drawers::format_stream_exec_rolled_back(12, loc),
                // result_grid
                result_grid::format_col_type("decimal(10,2)", loc),
                result_grid::format_col_source("orders", "amount", loc),
                result_grid::format_col_remarks("amount", "total", loc),
                result_grid::format_fallback_col_name(2, loc),
                result_grid::format_ctx_view_cell("payload", loc),
                result_grid::format_ctx_copy_cell("payload", loc),
                result_grid::format_ctx_copy_range_tsv(2, 3, loc),
                result_grid::format_ctx_copy_range_pipe(2, 3, loc),
                result_grid::format_ctx_copy_range_md(2, 3, loc),
                result_grid::format_ctx_copy_range_insert(2, 3, loc),
                result_grid::format_ctx_copy_selected_tsv(1, loc),
                result_grid::format_ctx_copy_selected_tsv(4, loc),
                result_grid::format_ctx_copy_selected_pipe(1, loc),
                result_grid::format_ctx_copy_selected_pipe(4, loc),
                result_grid::format_ctx_copy_selected_insert(1, loc),
                result_grid::format_ctx_copy_selected_insert(4, loc),
                result_grid::format_ctx_copy_column_all("email", loc),
                result_grid::format_ctx_batch_set_null(1, "email", loc),
                result_grid::format_ctx_batch_set_null(4, "email", loc),
                result_grid::format_copied_matrix_status("TSV", 1, 1, loc),
                result_grid::format_copied_matrix_status("TSV", 3, 2, loc),
                result_grid::format_copied_rows_tsv_status(1, loc),
                result_grid::format_copied_rows_tsv_status(5, loc),
                result_grid::format_copied_rows_pipe_status(1, loc),
                result_grid::format_copied_rows_pipe_status(5, loc),
                result_grid::format_copied_rows_insert_status(1, loc),
                result_grid::format_copied_rows_insert_status(5, loc),
                result_grid::format_committed_inline_edits(1, loc),
                result_grid::format_committed_inline_edits(3, loc),
                result_grid::format_conflict_detected("row changed", loc),
                result_grid::format_commit_failed("timeout", loc),
                result_grid::format_result_tab_single(12, loc),
                result_grid::format_result_tab_numbered(2, 12, loc),
                result_grid::format_script_log_tab(4, loc),
                result_grid::format_script_log_tab_with_failure(1, loc),
                result_grid::format_script_log_tab_with_failure(4, loc),
                result_grid::format_col_filter_active_tooltip(1, loc),
                result_grid::format_col_filter_active_tooltip(3, loc),
                result_grid::format_copy_btn_label("TSV", loc),
                result_grid::format_copy_tip_rows("TSV", 1, loc),
                result_grid::format_copy_tip_rows("TSV", 3, loc),
                result_grid::format_copy_tip_range("TSV", 1, 1, loc),
                result_grid::format_copy_tip_range("TSV", 2, 3, loc),
                result_grid::format_copy_tip_default("TSV", loc),
                result_grid::format_copy_now_menu_item("TSV", loc),
                result_grid::format_default_copy_format_item("TSV", loc),
                result_grid::format_discard_pending_tooltip(1, loc),
                result_grid::format_discard_pending_tooltip(4, loc),
                result_grid::format_commit_pending_tooltip(1, loc),
                result_grid::format_commit_pending_tooltip(4, loc),
                result_grid::format_page_size_option(500, loc),
                result_grid::format_row_range(1, 50, 50, loc),
                result_grid::format_selected_rows_badge(1, loc),
                result_grid::format_selected_rows_badge(5, loc),
                result_grid::format_selected_range_badge(2, 3, loc),
                result_grid::format_page_number(3, loc),
                result_grid::format_edit_bar_heading(4, Some("name"), loc),
                result_grid::format_edit_bar_heading(4, None, loc),
                result_grid::format_affected_rows_badge(1, loc),
                result_grid::format_affected_rows_badge(7, loc),
                result_grid::format_elapsed_ms_badge(25, loc),
                result_grid::format_commit_preview_summary(1, loc),
                result_grid::format_commit_preview_summary(3, loc),
                result_grid::format_commit_preview_failed("timeout", loc),
                result_grid::format_tab_result_status(1, 5, loc),
                result_grid::format_tab_result_status(25, 12, loc),
            ];
            for sample in samples {
                assert!(
                    !sample.trim().is_empty(),
                    "empty formatted output for {loc:?}"
                );
                if loc == Locale::En {
                    assert!(
                        !contains_cjk(&sample),
                        "English formatted output contains CJK: {sample:?}"
                    );
                }
            }
        }
    }
}
