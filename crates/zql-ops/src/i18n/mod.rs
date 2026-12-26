//! Trilingual message catalogs (`zh-CN` / `zh-TW` / `en`), dynamic formatters,
//! and async locale-scoping utilities for `zql-ops`.

pub mod backup_restore;
pub mod coordinator;
pub mod diff_transfer;
pub mod migration;
pub mod storage;

use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};
use zql_core::i18n::{Locale, current_locale, enter_locale};

/// Future wrapper that binds a specific [`Locale`] synchronously during each `poll`,
/// ensuring spawned tasks and async tests inherit or isolate locale without touching the
/// process-wide default locale or holding `!Send` guards across `.await`.
pub struct ScopedLocaleFuture<F> {
    locale: Locale,
    inner: Pin<Box<F>>,
}

impl<F: Future> Future for ScopedLocaleFuture<F> {
    type Output = F::Output;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let _guard = enter_locale(self.locale);
        self.inner.as_mut().poll(cx)
    }
}

/// Bind `locale` to an async future for each poll without mutating the global default locale.
pub fn with_locale_async<F: Future>(locale: Locale, fut: F) -> ScopedLocaleFuture<F> {
    ScopedLocaleFuture {
        locale,
        inner: Box::pin(fut),
    }
}

/// Spawn a Tokio task that inherits the caller's effective [`Locale`].
pub(crate) fn spawn_with_current_locale<F>(fut: F) -> tokio::task::JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    let locale = current_locale();
    tokio::spawn(with_locale_async(locale, fut))
}

#[cfg(test)]
mod tests {
    use super::*;
    use zql_core::i18n::{assert_messages_valid, contains_cjk, with_locale};

    fn assert_trilingual_formatter(name: &str, f: impl Fn() -> String) {
        let zh_cn = with_locale(Locale::ZhCn, &f);
        let zh_tw = with_locale(Locale::ZhTw, &f);
        let en = with_locale(Locale::En, &f);
        assert!(
            !zh_cn.trim().is_empty(),
            "{name}: zh-CN output must not be empty"
        );
        assert!(
            !zh_tw.trim().is_empty(),
            "{name}: zh-TW output must not be empty"
        );
        assert!(!en.trim().is_empty(), "{name}: en output must not be empty");
        assert!(
            !contains_cjk(&en),
            "{name}: English formatter leaked CJK: {en:?}"
        );
    }

    #[test]
    fn all_ops_dictionaries_are_complete_and_english_is_cjk_free() {
        assert_messages_valid(storage::StorageMsg::ALL, storage::StorageMsg::get);
        assert_messages_valid(coordinator::CoordMsg::ALL, coordinator::CoordMsg::get);
        assert_messages_valid(
            backup_restore::BackupRestoreMsg::ALL,
            backup_restore::BackupRestoreMsg::get,
        );
        assert_messages_valid(
            diff_transfer::DiffTransferMsg::ALL,
            diff_transfer::DiffTransferMsg::get,
        );
        assert_messages_valid(migration::MigrationMsg::ALL, migration::MigrationMsg::get);
    }

    #[test]
    fn storage_formatters_are_valid_in_all_locales() {
        use storage::*;
        assert_trilingual_formatter("probe_create_src", || format_probe_create_src_failed("io"));
        assert_trilingual_formatter("probe_write_src", || format_probe_write_src_failed("io"));
        assert_trilingual_formatter("probe_create_dst", || format_probe_create_dst_failed("io"));
        assert_trilingual_formatter("probe_read_dst", || format_probe_read_dst_failed("io"));
        assert_trilingual_formatter("local_canon", || format_local_canonicalize_dir_failed("io"));
        assert_trilingual_formatter("local_read", || format_local_read_backup_failed("io"));
        assert_trilingual_formatter("local_access", || format_local_access_dir_failed("io"));
        assert_trilingual_formatter("local_probe_ok", || format_local_probe_ok("/backups"));
        assert_trilingual_formatter("local_mkdir", || format_local_create_dir_failed("io"));
        assert_trilingual_formatter("local_resolve", || format_local_resolve_dir_failed("io"));
        assert_trilingual_formatter("local_copy", || format_local_copy_staging_failed("io"));
        assert_trilingual_formatter("local_rename", || format_local_rename_failed("io"));
        assert_trilingual_formatter("local_dl", || format_local_download_failed("io"));
        assert_trilingual_formatter("local_del", || format_local_delete_failed("io"));
        assert_trilingual_formatter("local_size", || format_local_size_failed("io"));
        assert_trilingual_formatter("local_list", || format_local_list_failed("io"));
        assert_trilingual_formatter("sftp_hs", || format_sftp_handshake_failed("eof"));
        assert_trilingual_formatter("sftp_key", || format_sftp_parse_key_failed("pem"));
        assert_trilingual_formatter("sftp_neg", || format_sftp_negotiate_failed("alg"));
        assert_trilingual_formatter("sftp_kauth", || format_sftp_key_auth_failed("denied"));
        assert_trilingual_formatter("sftp_pauth", || format_sftp_pwd_auth_failed("denied"));
        assert_trilingual_formatter("sftp_chan", || format_sftp_open_channel_failed("eof"));
        assert_trilingual_formatter("sftp_sub", || format_sftp_request_subsystem_failed("eof"));
        assert_trilingual_formatter("sftp_init", || format_sftp_init_session_failed("eof"));
        assert_trilingual_formatter("sftp_rddir", || format_sftp_read_dir_failed("/bak", "perm"));
        assert_trilingual_formatter("sftp_mkdir", || {
            format_sftp_mkdir_failed("/bak/sub", "perm")
        });
        assert_trilingual_formatter("sftp_probe", || {
            format_sftp_probe_ok("10.0.0.1", 22, "/bak")
        });
        assert_trilingual_formatter("open_staging", || format_open_local_staging_failed("io"));
        assert_trilingual_formatter("sftp_tmp", || format_sftp_create_temp_failed("io"));
        assert_trilingual_formatter("sftp_wr", || format_sftp_write_failed("io"));
        assert_trilingual_formatter("sftp_fl", || format_sftp_flush_failed("io"));
        assert_trilingual_formatter("sftp_rn", || format_sftp_rename_failed("io"));
        assert_trilingual_formatter("sftp_open", || format_sftp_open_failed("io"));
        assert_trilingual_formatter("local_cache", || format_create_local_cache_failed("io"));
        assert_trilingual_formatter("sftp_rd", || format_sftp_read_failed("io"));
        assert_trilingual_formatter("sftp_del", || format_sftp_delete_failed("io"));
        assert_trilingual_formatter("sftp_sz", || format_sftp_size_failed("io"));
        assert_trilingual_formatter("sftp_ls", || format_sftp_list_failed("io"));
        assert_trilingual_formatter("ftps_cv", || format_ftps_cert_verifier_failed("tls"));
        assert_trilingual_formatter("ftps_tls", || format_ftps_tls_init_failed("tls"));
        assert_trilingual_formatter("ftp_conn", || format_ftp_connect_failed("refused"));
        assert_trilingual_formatter("ftps_hs", || format_ftps_handshake_failed("tls"));
        assert_trilingual_formatter("ftp_login", || format_ftp_login_failed("530"));
        assert_trilingual_formatter("ftp_bin", || format_ftp_binary_mode_failed("500"));
        assert_trilingual_formatter("ftp_cwd", || format_ftp_cwd_failed("550"));
        assert_trilingual_formatter("ftp_mkdir", || format_ftp_mkdir_failed("bak", "550"));
        assert_trilingual_formatter("ftp_probe", || format_ftp_probe_ok("10.0.0.1", 21, "/"));
        assert_trilingual_formatter("ftp_up", || format_ftp_upload_failed("io"));
        assert_trilingual_formatter("ftp_rn", || format_ftp_rename_failed("io"));
        assert_trilingual_formatter("ftp_dl", || format_ftp_download_failed("io"));
        assert_trilingual_formatter("dl_cache", || format_create_download_cache_failed("io"));
        assert_trilingual_formatter("ftp_stream", || format_ftp_stream_cache_failed("io"));
        assert_trilingual_formatter("ftp_fin", || format_ftp_finish_stream_failed("io"));
        assert_trilingual_formatter("ftp_del", || format_ftp_delete_failed("io"));
        assert_trilingual_formatter("ftp_sz", || format_ftp_size_failed("io"));
        assert_trilingual_formatter("ftp_ls", || format_ftp_list_failed("io"));
        assert_trilingual_formatter("mount_req", || format_mount_require_dir("SMB", "smbShare"));
        assert_trilingual_formatter("sp_disabled", || format_storage_profile_disabled("nas-1"));
        assert_trilingual_formatter("sp_unsup", || format_unsupported_storage_type("WEBDAV"));
        assert_trilingual_formatter("net_local", || format_network_local_staging_io("io"));
        assert_trilingual_formatter("net_timeout", || format_network_connect_timeout("SMB"));
        assert_trilingual_formatter("net_probe", || format_network_probe_ok("NFSv3"));
        assert_trilingual_formatter("nfs_to", || format_nfs_rpc_timeout(StorageMsg::NfsOpLookup));
        assert_trilingual_formatter("nfs_comm", || {
            format_nfs_rpc_comm_failed(StorageMsg::NfsOpWrite)
        });
        assert_trilingual_formatter("nfs_err", || {
            format_nfs_rpc_failed(StorageMsg::NfsOpReadFile, "NFS3ERR_ACCES")
        });
        assert_trilingual_formatter("smb_err", || {
            format_smb_error(StorageMsg::SmbErrAccessDenied, "AccessDenied")
        });
    }

    #[test]
    fn coordinator_formatters_are_valid_in_all_locales() {
        use coordinator::*;
        assert_trilingual_formatter("script_lim_1", || format_script_concurrency_limit(1, 1));
        assert_trilingual_formatter("script_lim_2", || format_script_concurrency_limit(2, 2));
        assert_trilingual_formatter("conflict_restore", || {
            format_conflict_with_restore("restore-1", CoordMsg::KindBackup)
        });
        assert_trilingual_formatter("conflict_sched", || {
            format_conflict_scheduled_query_busy(CoordMsg::KindBackup, "nightly")
        });
        assert_trilingual_formatter("conflict_heavy", || {
            format_conflict_heavy_op_busy(CoordMsg::KindBackup, "nightly")
        });
        assert_trilingual_formatter("cl_q_exp_up", || format_cleanup_query_expired_uploads("db"));
        assert_trilingual_formatter("cl_r_exp_up", || format_cleanup_read_expired_uploads("db"));
        assert_trilingual_formatter("cl_p_exp_up", || format_cleanup_parse_expired_uploads("db"));
        assert_trilingual_formatter("cl_q_act_up", || format_cleanup_query_active_uploads("db"));
        assert_trilingual_formatter("cl_r_act_up", || format_cleanup_read_active_uploads("db"));
        assert_trilingual_formatter("cl_q_stg", || format_cleanup_query_expired_staging("db"));
        assert_trilingual_formatter("cl_r_stg", || format_cleanup_read_expired_staging("db"));
        assert_trilingual_formatter("cl_p_stg", || format_cleanup_parse_expired_staging("db"));
        assert_trilingual_formatter("sql_open", || format_sql_file_open_failed("io"));
        assert_trilingual_formatter("sql_hdr", || format_sql_file_read_header_failed("io"));
        assert_trilingual_formatter("sql_seek", || format_sql_file_seek_failed("io"));
        assert_trilingual_formatter("sql_read", || format_sql_file_read_failed("io"));
        assert_trilingual_formatter("sql_u16", || format_sql_file_read_utf16_failed("io"));
        assert_trilingual_formatter("sql_acc", || format_sql_file_access_failed("a.sql", "io"));
        assert_trilingual_formatter("sql_cmt", || format_sql_file_commit_failed("err"));
        assert_trilingual_formatter("sql_done_1", || format_sql_file_executed_statements(1));
        assert_trilingual_formatter("sql_done_5", || format_sql_file_executed_statements(5));
        assert_trilingual_formatter("cmd_ret_1", || format_cmd_returned_rows(1));
        assert_trilingual_formatter("cmd_ret_3", || format_cmd_returned_rows(3));
        assert_trilingual_formatter("cmd_aff_1", || format_cmd_affected_rows(1));
        assert_trilingual_formatter("cmd_aff_4", || format_cmd_affected_rows(4));
        assert_trilingual_formatter("cmd_ok", || format_cmd_log_ok(1, 1, 2, 15, "ok"));
        assert_trilingual_formatter("cmd_ce", || format_cmd_compile_error(3, 5, "PLS-00103"));
        assert_trilingual_formatter("cmd_err", || format_cmd_log_error(2, 4, 6, "syntax"));
        assert_trilingual_formatter("cmd_sync", || format_cmd_sync_status_failed("db"));
        assert_trilingual_formatter("tx_rb", || format_tx_rollback_failed("UNIQUE", "closed"));
        assert_trilingual_formatter("sched_lim", || {
            format_scheduled_query_row_limit_exceeded(100_000)
        });
        assert_trilingual_formatter("sched_exp_1", || format_scheduled_query_exported_rows(1));
        assert_trilingual_formatter("sched_exp_9", || format_scheduled_query_exported_rows(9));
    }

    #[test]
    fn backup_restore_formatters_are_valid_in_all_locales() {
        use backup_restore::*;
        assert_trilingual_formatter("bk_dir", || format_backup_create_dir_failed("io"));
        assert_trilingual_formatter("bk_sz", || format_backup_remote_size_mismatch(100, 50));
        assert_trilingual_formatter("bk_up", || format_backup_local_ok_upload_failed("timeout"));
        assert_trilingual_formatter("bk_cr", || format_backup_create_file_failed("io"));
        assert_trilingual_formatter("bk_wr", || format_backup_write_file_failed("io"));
        assert_trilingual_formatter("bk_fl", || format_backup_flush_file_failed("io"));
        assert_trilingual_formatter("bk_meth", || format_backup_unsupported_native_method("FOO"));
        assert_trilingual_formatter("bk_ep", || format_backup_parse_endpoint_failed("jdbc:x"));
        assert_trilingual_formatter("bk_nat_cr", || {
            format_backup_create_native_file_failed("io")
        });
        assert_trilingual_formatter("bk_nat_tool", || format_backup_unsupported_native_tool("x"));
        assert_trilingual_formatter("bk_spawn", || {
            format_backup_spawn_native_failed("pg_dump", "io")
        });
        assert_trilingual_formatter("bk_wait", || format_backup_wait_native_failed("io"));
        assert_trilingual_formatter("bk_exit", || {
            format_backup_native_exit_failed("pg_dump", Some(1), "")
        });
        assert_trilingual_formatter("bk_open", || format_backup_file_open_failed("io"));
        assert_trilingual_formatter("bk_read", || format_backup_file_read_failed("io"));
        assert_trilingual_formatter("nt_unavail", || {
            format_native_tool_unavailable("pg_dump", "missing")
        });
        assert_trilingual_formatter("nt_ov", || format_native_tool_override_failed("perm"));
        assert_trilingual_formatter("nt_name", || {
            format_native_tool_name_not_allowed("mysqldump", "sh", "mysqldump / mariadb-dump")
        });
        assert_trilingual_formatter("nt_arg", || format_native_arg_invalid("schema", "--bad"));
        assert_trilingual_formatter("nt_probe_sig", || {
            format_native_probe_unrecognized_output("pg_dump", Some(1))
        });
        assert_trilingual_formatter("nt_nf", || {
            format_native_tool_not_found("mysqldump / mariadb-dump")
        });
        assert_trilingual_formatter("nt_to", || format_native_probe_timeout(3));
        assert_trilingual_formatter("nt_ec", || format_native_probe_exit_code(Some(127)));
        assert_trilingual_formatter("ora_dir", || format_oracle_parfile_dir_failed("io"));
        assert_trilingual_formatter("ora_cr", || format_oracle_parfile_create_failed("io"));
        assert_trilingual_formatter("ora_wr", || format_oracle_parfile_write_failed("io"));
        assert_trilingual_formatter("arg_block", || {
            format_native_extra_arg_not_allowed("pg_dump", "-f")
        });
        assert_trilingual_formatter("arg_miss", || format_native_extra_arg_missing_value("-j"));
        assert_trilingual_formatter("arg_bad", || {
            format_native_extra_arg_invalid_value("-j", "../x")
        });
        assert_trilingual_formatter("rs_cdir", || format_restore_create_cache_dir_failed("io"));
        assert_trilingual_formatter("rs_pub", || format_restore_publish_cache_failed("io"));
        assert_trilingual_formatter("rs_udir", || format_restore_create_upload_dir_failed("io"));
        assert_trilingual_formatter("rs_usave", || format_restore_save_upload_failed("io"));
        assert_trilingual_formatter("rs_safe_1", || {
            format_restore_conflict_safe(1, &["users".into()])
        });
        assert_trilingual_formatter("rs_append_2", || {
            format_restore_conflict_append(2, &["users".into(), "orders".into()])
        });
        assert_trilingual_formatter("rs_over_2", || {
            format_restore_conflict_overwrite(2, &["users".into(), "orders".into()])
        });
        assert_trilingual_formatter("rs_xdb", || {
            format_restore_cross_db_warning("mysql", "postgres")
        });
        assert_trilingual_formatter("rs_acc", || format_restore_file_access_failed("io"));
        assert_trilingual_formatter("rs_ntm", || {
            format_restore_native_tool_mismatch("PG_DUMP", "pg_restore", "MySQL")
        });
        assert_trilingual_formatter("rs_notx", || {
            format_restore_no_transactions_warning("ClickHouse")
        });
        assert_trilingual_formatter("rs_impddl", || format_restore_implicit_ddl_warning("MySQL"));
        assert_trilingual_formatter("rs_title", || format_restore_op_title("backup.sql"));
        assert_trilingual_formatter("rs_ep", || format_restore_parse_endpoint_failed("jdbc:x"));
        assert_trilingual_formatter("rs_osql", || format_restore_open_sql_failed("io"));
        assert_trilingual_formatter("rs_unt", || format_restore_unsupported_native_tool("x"));
        assert_trilingual_formatter("rs_sp", || {
            format_restore_spawn_native_failed("mysql", "io")
        });
        assert_trilingual_formatter("rs_wt", || format_restore_wait_native_failed("io"));
        assert_trilingual_formatter("rs_ex", || {
            format_restore_native_exit_failed("mysql", Some(1), "boom")
        });
        assert_trilingual_formatter("rs_ok", || format_restore_native_success("pg_restore"));
        assert_trilingual_formatter("rs_drop", || format_restore_overwrite_drop_failed("locked"));
        assert_trilingual_formatter("rs_stmt", || format_restore_stmt_failed(3, 12, "syntax"));
        assert_trilingual_formatter("rs_cmt_unk", || {
            format_restore_commit_unknown("reset by peer")
        });
        assert_trilingual_formatter("rs_done_skip", || {
            format_restore_executed_with_skipped_ddl(5, 1)
        });
        assert_trilingual_formatter("rs_done", || format_restore_executed(1));
        assert_trilingual_formatter("rs_pg", || format_restore_pg_dump_target_mismatch("MySQL"));
        assert_trilingual_formatter("rs_ora", || {
            format_restore_oracle_dmp_target_mismatch("MySQL")
        });
        assert_trilingual_formatter("rs_ncli", || {
            format_restore_native_cli_unsupported("SQLite")
        });
        assert_trilingual_formatter("rs_fmt", || format_restore_unsupported_format("ZIP"));
        assert_trilingual_formatter("rs_unrel", || format_restore_unreliable_target(7));
    }

    #[test]
    fn diff_transfer_formatters_are_valid_in_all_locales() {
        use diff_transfer::*;
        assert_trilingual_formatter("sd_src", || {
            format_schema_diff_read_table_failed(DiffSide::Source, "users", "denied")
        });
        assert_trilingual_formatter("sd_dst", || {
            format_schema_diff_read_table_failed(DiffSide::Target, "users", "denied")
        });
        assert_trilingual_formatter("sd_cddl", || {
            format_schema_diff_create_ddl_failed("t", "err")
        });
        assert_trilingual_formatter("sd_add_1", || format_schema_diff_added_table(1));
        assert_trilingual_formatter("sd_add_3", || format_schema_diff_added_table(3));
        assert_trilingual_formatter("sd_addl", || {
            format_schema_diff_alter_ddl_failed("t", "err")
        });
        assert_trilingual_formatter("dr_add", || format_snapshot_drift_added_table(2));
        assert_trilingual_formatter("d_acol", || format_diff_added_column("c", "INT"));
        assert_trilingual_formatter("d_type", || {
            format_diff_column_type_changed("c", "INT", "BIGINT")
        });
        assert_trilingual_formatter("d_null", || {
            format_diff_column_nullable_changed("c", true, false)
        });
        assert_trilingual_formatter("d_def", || format_diff_column_default_changed("c", "", "0"));
        assert_trilingual_formatter("d_ai", || {
            format_diff_column_auto_inc_changed("c", false, true)
        });
        assert_trilingual_formatter("d_cmt", || format_diff_column_comment_changed("c"));
        assert_trilingual_formatter("d_ecol_s", || format_diff_extra_column("c", false));
        assert_trilingual_formatter("d_ecol_d", || format_diff_extra_column("c", true));
        assert_trilingual_formatter("d_pk", || format_diff_pk_changed("id", "id, tenant_id"));
        assert_trilingual_formatter("d_aidx", || format_diff_added_index("idx_a"));
        assert_trilingual_formatter("d_cidx", || format_diff_index_changed("idx_a"));
        assert_trilingual_formatter("d_eidx_s", || format_diff_extra_index("idx_a", false));
        assert_trilingual_formatter("d_eidx_d", || format_diff_extra_index("idx_a", true));
        assert_trilingual_formatter("dd_busy", || format_data_diff_busy(2));
        assert_trilingual_formatter("dd_so", || format_data_diff_src_only_col("a"));
        assert_trilingual_formatter("dd_bin", || format_data_diff_binary_col_skipped("b"));
        assert_trilingual_formatter("dd_do", || format_data_diff_dst_only_col("c"));
        assert_trilingual_formatter("dd_key", || format_data_diff_key_not_comparable("k"));
        assert_trilingual_formatter("dd_trunc", || format_data_diff_truncated(2000));
        assert_trilingual_formatter("dd_rows", || format_data_diff_too_many_rows("t", 50_000));
        assert_trilingual_formatter("dd_cell", || format_data_diff_cell_limit("c", 262_144));
        assert_trilingual_formatter("dd_dup", || format_data_diff_duplicate_key("t"));
        assert_trilingual_formatter("sn_ser", || format_snapshot_serialize_failed("err"));
        assert_trilingual_formatter("sn_unc", || format_snapshot_unchanged_msg(10, 1));
        assert_trilingual_formatter("sn_cap", || format_snapshot_captured_msg(42, 5, 2));
        assert_trilingual_formatter("sn_parse", || format_snapshot_parse_failed("err"));
        assert_trilingual_formatter("sn_aud_1", || format_snapshot_audit_found(1));
        assert_trilingual_formatter("sn_aud_3", || format_snapshot_audit_found(3));
        assert_trilingual_formatter("sn_rd", || format_snapshot_read_table_failed("t", "err"));
        assert_trilingual_formatter("tx_bin", || {
            format_transfer_binary_col_unsupported("blob_c")
        });
        assert_trilingual_formatter("tx_pt", || format_transfer_prepare_title("orders"));
        assert_trilingual_formatter("tx_dir", || format_transfer_create_dir_failed("io"));
        assert_trilingual_formatter("tx_stg", || format_transfer_create_staging_failed("io"));
        assert_trilingual_formatter("tx_wr", || format_transfer_write_script_failed("io"));
        assert_trilingual_formatter("tx_cm", || {
            format_transfer_conflict_mode_unsupported("SQLite", "Replace")
        });
        assert_trilingual_formatter("tx_fl", || format_transfer_flush_script_failed("io"));
        assert_trilingual_formatter("tx_pub", || format_transfer_publish_script_failed("io"));
        assert_trilingual_formatter("tx_pmsg", || format_transfer_prepared_message(1, 1));
        assert_trilingual_formatter("tx_pmsg2", || format_transfer_prepared_message(10, 2));
        assert_trilingual_formatter("tx_title", || format_transfer_title("orders"));
        assert_trilingual_formatter("ds_len", || format_search_keyword_too_long(256));
        assert_trilingual_formatter("ds_stop", || format_search_stopped_manually(1, 5));
        assert_trilingual_formatter("ds_tlim", || format_search_table_limit(10, 25));
        assert_trilingual_formatter("ds_time", || format_search_time_budget(30, 4, 10));
        assert_trilingual_formatter("ds_skip", || format_search_table_skipped("t", "err"));
        assert_trilingual_formatter("ds_bin", || format_search_binary_col_skipped("t", "b"));
        assert_trilingual_formatter("ds_samp", || format_search_sample_limit(20));
        assert_trilingual_formatter("ds_fail", || format_search_table_failed("t", "err"));
        assert_trilingual_formatter("ds_pfail", || format_search_partial_failures(2, 10));
        assert_trilingual_formatter("se_ddl", || {
            format_schema_export_ddl_failed("TABLE", "t", "err")
        });
    }

    #[test]
    fn migration_formatters_are_valid_in_all_locales() {
        use migration::*;
        assert_trilingual_formatter("mig_prod", || format_target_prod_warning("prod-db"));
        assert_trilingual_formatter("mig_dir", || format_direct_job_title(7));
        assert_trilingual_formatter("mig_exp", || format_export_job_title("a.zqlpkg"));
        assert_trilingual_formatter("mig_exp_err", || format_export_incomplete_failed("io"));
        assert_trilingual_formatter("mig_imp", || format_import_job_title("a.zqlpkg", "dst"));
        assert_trilingual_formatter("mig_ret_none", || format_retry_no_failed_items(7));
        assert_trilingual_formatter("mig_ret", || format_retry_job_title(7));
        assert_trilingual_formatter("mig_ver", || format_verify_job_title(7));
        assert_trilingual_formatter("mig_vok_1", || format_verify_passed("L3_FULL_HASH", 1));
        assert_trilingual_formatter("mig_vok_4", || format_verify_passed("L3_FULL_HASH", 4));
        assert_trilingual_formatter("mig_vrow", || format_verify_row_mismatch(10, 8));
        assert_trilingual_formatter("mig_vdig", || format_verify_digest_mismatch("aaa", "bbb"));
        assert_trilingual_formatter("mig_job_nf", || format_job_not_found(9));
        assert_trilingual_formatter("mig_art_nf", || format_artifact_not_found(3));
        assert_trilingual_formatter("mig_prog", || {
            format_program_object_warning("VIEW", "v_orders")
        });
        assert_trilingual_formatter("mig_exists", || format_target_table_exists_fail("orders"));
        assert_trilingual_formatter("mig_unk", || {
            format_unknown_type_fallback("t", "c", "MYTYPE", "TEXT")
        });
        assert_trilingual_formatter("mig_dec", || {
            format_invalid_decimal_literal("1; DROP TABLE x")
        });
        assert_trilingual_formatter("mig_sql", || format_metadata_sqlite_err("busy"));
        assert_trilingual_formatter("mig_io", || format_migration_io_err("eof"));
        assert_trilingual_formatter("zqlb_cell", || format_zqlb_cell_limit(1024));
        assert_trilingual_formatter("zqlb_bomb", || format_zqlb_gzip_bomb(1024));
        assert_trilingual_formatter("zqlb_codec", || format_zqlb_unsupported_codec(9));
        assert_trilingual_formatter("zqlb_cols", || format_zqlb_column_count_mismatch(3, 2));
        assert_trilingual_formatter("zqlb_ver", || format_zqlb_unsupported_version(2));
        assert_trilingual_formatter("zqlb_ccnt", || format_zqlb_invalid_column_count(0, 10_000));
        assert_trilingual_formatter("zqlb_tot", || format_zqlb_total_decompressed_limit(1024));
        assert_trilingual_formatter("zqlb_mark", || format_zqlb_invalid_row_marker(0x7F));
        assert_trilingual_formatter("zqlb_flen", || format_zqlb_frame_too_large(999, 512));
        assert_trilingual_formatter("zqlb_ftr", || format_zqlb_frame_truncated(100, 40));
        assert_trilingual_formatter("zqlb_st", || format_zqlb_stream_too_large(1024));
        assert_trilingual_formatter("zqlb_tag", || format_zqlb_unknown_cell_tag(99));
        assert_trilingual_formatter("pkg_ver", || format_zqlpkg_unsupported_version(9));
        assert_trilingual_formatter("pkg_cs", || {
            format_zqlpkg_checksum_mismatch("schema.json", "aaa", "bbb")
        });
        assert_trilingual_formatter("pkg_pcs", || {
            format_zqlpkg_part_checksum_failed("data/t_0001/part-00001.zqlb")
        });
        assert_trilingual_formatter("pkg_miss", || {
            format_zqlpkg_missing_entry("manifest.json", "nf")
        });
        assert_trilingual_formatter("pkg_decl", || {
            format_zqlpkg_entry_declared_too_large("schema.json", 1024)
        });
        assert_trilingual_formatter("pkg_exp", || {
            format_zqlpkg_entry_expanded_too_large("schema.json", 1024)
        });
        assert_trilingual_formatter("zqlb_u8", || format_zqlb_utf8_failed("invalid"));
        assert_trilingual_formatter("pkg_io", || format_package_io_err("eof"));
        assert_trilingual_formatter("pkg_json", || format_package_json_err("eof"));
        assert_trilingual_formatter("pkg_zip", || format_package_zip_err("corrupt"));

        let sample_job = zql_store::MigrationJobRecord {
            id: 42,
            mode: "DIRECT".into(),
            source_kind: "CONNECTION".into(),
            source_connection_id: Some(1),
            source_artifact_id: None,
            source_db_type: "sqlite".into(),
            source_schema: Some("main".into()),
            target_connection_id: Some(2),
            target_db_type: "postgresql".into(),
            target_schema: Some("public".into()),
            output_artifact_id: None,
            conflict_mode: "RECREATE".into(),
            options_json: "{}".into(),
            assessment_json: None,
            snapshot_token: None,
            status: "COMPLETED".into(),
            phase: Some("DONE".into()),
            total_items: 1,
            completed_items: 1,
            failed_items: 0,
            total_rows: 10,
            migrated_rows: 10,
            migrated_bytes: 512,
            verify_status: Some("PASSED".into()),
            verify_report_json: None,
            actor: "tester".into(),
            started_at: None,
            finished_at: None,
            created_at: "2026-01-01T00:00:00Z".into(),
        };
        let sample_items = vec![zql_store::MigrationItemRecord {
            id: 1,
            job_id: 42,
            item_kind: "TABLE".into(),
            source_name: "orders".into(),
            target_name: "orders".into(),
            table_id: Some("t_0001".into()),
            execution_order: 0,
            status: "COMPLETED".into(),
            source_rows: 10,
            migrated_rows: 10,
            migrated_bytes: 512,
            total_parts: 1,
            completed_parts: 1,
            checkpoint_json: None,
            ddl_json: None,
            warnings_json: None,
            verify_status: Some("PASSED".into()),
            verify_detail_json: None,
            error_message: None,
            started_at: None,
            finished_at: None,
        }];
        let sample_report = crate::migration::MigrationVerificationReport {
            job_id: 42,
            level: crate::migration::VerificationLevel::L3FullHash,
            passed: true,
            verified_at: "2026-01-01T00:01:00Z".into(),
            tables: vec![crate::migration::TableVerificationResult {
                source_name: "orders".into(),
                target_name: "orders".into(),
                level: crate::migration::VerificationLevel::L3FullHash,
                source_rows: 10,
                target_rows: 10,
                source_digest: Some("abc".into()),
                target_digest: Some("abc".into()),
                passed: true,
                message: "OK".into(),
            }],
        };
        assert_trilingual_formatter("mig_markdown_report", || {
            format_markdown_report(&sample_job, &sample_items, Some(&sample_report))
        });
    }
}
