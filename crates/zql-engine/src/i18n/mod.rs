//! Trilingual (`zh-CN` / `zh-TW` / `en`) message catalogs and dynamic formatters for `zql-engine`.

pub mod drivers;
pub mod ops;
pub mod sql;

pub use drivers::DriverMsg;
pub use ops::OpsMsg;
pub use sql::SqlMsg;

#[cfg(test)]
mod tests {
    use super::*;
    use zql_core::i18n::{Locale, assert_messages_valid, contains_cjk, with_locale};
    use zql_core::{DbType, ImportConflictMode, SchemaObjectKind};

    #[test]
    fn engine_dictionaries_are_complete_and_clean() {
        assert_messages_valid(DriverMsg::ALL, DriverMsg::get);
        assert_messages_valid(SqlMsg::ALL, SqlMsg::get);
        assert_messages_valid(OpsMsg::ALL, OpsMsg::get);
    }

    #[test]
    fn engine_formatters_produce_valid_trilingual_output() {
        for &loc in Locale::ALL {
            with_locale(loc, || {
                let samples = [
                    // drivers
                    drivers::format_sql_timeout(1),
                    drivers::format_sql_timeout(30),
                    drivers::format_agent_spawn_failed("zql-jdbc-agent", "/usr/bin/java", "io"),
                    drivers::format_agent_missing_stdin("zql-jdbc-agent"),
                    drivers::format_agent_missing_stdout("zql-jdbc-agent"),
                    drivers::format_agent_unexpected_exit("zql-jdbc-agent"),
                    drivers::format_agent_exited_retry("zql-jdbc-agent"),
                    drivers::format_agent_serialize_failed("err"),
                    drivers::format_agent_send_failed("zql-jdbc-agent", "broken pipe"),
                    drivers::format_agent_response_timeout("zql-jdbc-agent", 1),
                    drivers::format_agent_response_timeout("zql-jdbc-agent", 15),
                    drivers::format_agent_channel_closed("zql-jdbc-agent"),
                    drivers::format_agent_parse_ping_failed("eof"),
                    drivers::format_agent_build_open_params_failed("err"),
                    drivers::format_agent_parse_open_failed("eof"),
                    drivers::format_agent_parse_method_failed("session.query", "eof"),
                    drivers::format_extension_label(DbType::Oracle, "orai18n"),
                    drivers::format_maven_driver_installed(DbType::H2),
                    drivers::format_maven_charset_ext_installed(DbType::Oracle, "orai18n"),
                    drivers::format_no_trusted_download_source(DbType::PostgreSql),
                    drivers::format_jre_create_extract_dir_failed("io"),
                    drivers::format_jre_open_archive_failed("/tmp/jre.zip", "io"),
                    drivers::format_jre_invalid_zip("bad"),
                    drivers::format_jre_read_zip_entry_failed("bad"),
                    drivers::format_jre_create_dir_failed("io"),
                    drivers::format_jre_create_parent_dir_failed("io"),
                    drivers::format_jre_write_file_failed("io"),
                    drivers::format_jre_extract_file_failed("io"),
                    drivers::format_jre_read_tar_failed("bad"),
                    drivers::format_jre_read_tar_entry_failed("bad"),
                    drivers::format_jre_read_path_failed("bad"),
                    drivers::format_fetch_java_info_failed("net"),
                    drivers::format_parse_java_info_failed("json"),
                    drivers::format_create_java_staging_dir_failed("io"),
                    drivers::format_create_java_dir_failed("io"),
                    drivers::format_install_java_failed("io"),
                    drivers::format_cannot_read_component_file("/tmp/a.jar", "io"),
                    drivers::format_read_component_file_failed("/tmp/a.jar", "io"),
                    drivers::format_component_checksum_mismatch("aaa", "bbb"),
                    drivers::format_create_component_dir_failed("/tmp/d", "io"),
                    drivers::format_component_file_not_found("/tmp/a.jar"),
                    drivers::format_open_component_file_failed("io"),
                    drivers::format_create_temp_component_file_failed("io"),
                    drivers::format_copy_component_file_failed("io"),
                    drivers::format_flush_temp_component_file_failed("/tmp/a.part", "io"),
                    drivers::format_write_component_file_failed("/tmp/a.jar", "io"),
                    drivers::format_cannot_read_selected_driver("io"),
                    drivers::format_cannot_read_jdbc_driver("/tmp/a.jar", "io"),
                    drivers::format_read_jdbc_driver_failed("io"),
                    drivers::format_imported_jdbc_driver(DbType::H2),
                    drivers::format_create_component_staging_dir_failed("io"),
                    drivers::format_verifying_and_installing_component("JDBC"),
                    drivers::format_downloading_component("JDBC"),
                    drivers::format_download_component_failed("net"),
                    drivers::format_download_component_http_failed("404"),
                    drivers::format_create_download_staging_dir_failed("io"),
                    drivers::format_create_download_staging_file_failed("io"),
                    drivers::format_read_download_component_failed("JDBC", "io"),
                    drivers::format_write_download_staging_failed("JDBC", "io"),
                    drivers::format_downloading_component_progress("JDBC", "50%"),
                    drivers::format_flush_download_staging_failed("JDBC", "io"),
                    drivers::format_persist_download_staging_failed("JDBC", "io"),
                    drivers::format_sync_download_staging_failed("JDBC", "io"),
                    drivers::format_labeled_sha256_mismatch("JDBC", "aaa", "bbb"),
                    drivers::format_create_download_client_failed("tls"),
                    drivers::format_endpoint_note("db.local", 1521),
                    drivers::format_component_prepare_failed(DbType::Oracle, "", "net"),
                    drivers::format_init_sql_failed("syntax"),
                    drivers::format_jdbc_missing_java(DbType::Dameng, ""),
                    drivers::format_jdbc_missing_bundled_agent(DbType::Oracle, ""),
                    drivers::format_external_agent_not_found(
                        DbType::Oracle,
                        "/tmp/agents",
                        "oracle",
                        "ORACLE",
                    ),
                    drivers::format_h2_pg_compat_hint("missing java"),
                    drivers::format_summary_external_agent_detected("zql-agent-oracle"),
                    drivers::format_action_hint_prepare_or_import_jar("ojdbc11.jar"),
                    drivers::format_summary_jdbc_missing_companions("ojdbc11.jar", "orai18n"),
                    drivers::format_action_hint_missing_companions("orai18n"),
                    drivers::format_summary_jdbc_ready("h2-2.2.224.jar"),
                    drivers::format_driver_summary_probe_failed("join"),
                    drivers::format_endpoint_parsed("db.local", 1521, "ORCL"),
                    drivers::format_endpoint_unrecognized("bad://url"),
                    drivers::format_driver_not_ready(DbType::Dameng, "ep", "hint"),
                    drivers::format_h2_embedded_diagnostic("jdbc:h2:mem:test"),
                    drivers::format_clickhouse_parse_url_failed("bad"),
                    drivers::format_init_http_client_failed("tls"),
                    drivers::format_clickhouse_sql_timeout(1),
                    drivers::format_clickhouse_sql_timeout(10),
                    drivers::format_clickhouse_http_failed("net"),
                    drivers::format_clickhouse_read_timeout(1),
                    drivers::format_clickhouse_read_timeout(10),
                    drivers::format_clickhouse_read_failed("io"),
                    drivers::format_clickhouse_http_status("500", "boom"),
                    drivers::format_clickhouse_missing_param(2, 1),
                    drivers::format_clickhouse_parse_json_failed("eof"),
                    drivers::format_mssql_parse_url_failed("bad"),
                    drivers::format_mssql_tcp_failed("refused"),
                    drivers::format_mssql_tds_handshake_failed("tls"),
                    drivers::format_mssql_exec_failed("err"),
                    drivers::format_mysql_parse_url_failed("bad"),
                    drivers::format_mysql_connect_failed("refused"),
                    drivers::format_mysql_tls_connect_failed("tls"),
                    drivers::format_mysql_exec_failed("err"),
                    drivers::format_init_tls_config_failed("tls"),
                    drivers::format_pg_parse_url_failed("bad"),
                    drivers::format_pg_tls_connect_failed("tls"),
                    drivers::format_pg_connect_failed("refused"),
                    drivers::format_pg_cancelled_or_timeout("cancelled"),
                    drivers::format_pg_db_error("42P01", "missing"),
                    drivers::format_pg_exec_failed("err"),
                    drivers::format_pg_numeric_invalid_exp("1eX"),
                    drivers::format_pg_numeric_invalid_value("abc"),
                    drivers::format_pg_param_adapt_failed(1, "bad"),
                    drivers::format_pg_int_out_of_range(999999, "INT2"),
                    drivers::format_pg_parse_type_with_err("x", "INT4", "err"),
                    drivers::format_pg_parse_type_failed("x", "BOOL"),
                    drivers::format_sqlite_open_failed("/tmp/a.db", "io"),
                    drivers::format_sqlite_spawn_worker_failed("os"),
                    drivers::format_sqlite_exec_failed("constraint"),
                    drivers::format_ssh_connect_timeout("bastion", 22),
                    drivers::format_ssh_connect_failed("eof"),
                    drivers::format_ssh_auth_failed("key"),
                    drivers::format_ssh_bind_local_port_failed("io"),
                    drivers::format_ssh_read_local_port_failed("io"),
                    drivers::format_pool_exhausted("prod", 10),
                    drivers::format_max_active_pools_reached(64),
                    drivers::format_ssh_tunnel_parse_url_failed("bad"),
                    drivers::format_connection_test_ok("SQLite", "3.45.0"),
                    drivers::format_agent_send_timeout("zql-jdbc-agent", 5),
                    drivers::format_clickhouse_response_too_large(128),
                    drivers::format_oceanbase_mode_mismatch(DbType::OceanBaseMySql, "ORACLE"),
                    drivers::format_oceanbase_mode_mismatch(DbType::OceanBaseOracle, "MYSQL"),
                    drivers::format_pg_timestamptz_missing_tz("2026-01-01 00:00:00"),
                    // sql
                    sql::format_script_too_many_statements(500),
                    sql::format_explain_unsupported(DbType::ClickHouse),
                    sql::format_manual_tx_statement_rejected("Ddl"),
                    sql::format_active_sessions_unsupported(DbType::Sqlite),
                    sql::format_read_active_sessions_failed("perm"),
                    sql::format_read_blocking_sessions_failed("perm"),
                    sql::format_blocking_analysis_unsupported(DbType::Sqlite),
                    sql::format_kill_session_unsupported(DbType::Sqlite),
                    sql::format_invalid_session_id("abc"),
                    sql::format_kill_session_failed("101", "denied"),
                    sql::format_kill_session_no_effect("101"),
                    // ops
                    ops::format_update_conflict(0),
                    ops::format_update_conflict(2),
                    ops::format_commit_changes_exceeded(1001, 1000),
                    ops::format_unknown_column_in_change(OpsMsg::OpInsertRow, "bad_col"),
                    ops::format_binary_column_not_editable("payload", "BLOB"),
                    ops::format_filter_parse_integer("age", "abc"),
                    ops::format_filter_parse_float("rate", "abc"),
                    ops::format_filter_parse_decimal("price", "abc"),
                    ops::format_filter_parse_boolean("active", "maybe"),
                    ops::format_filter_between_bounds("id"),
                    ops::format_filter_in_requires_value("status"),
                    ops::format_invalid_mysql_ident_value(OpsMsg::MysqlIdentEngine, "bad!"),
                    ops::format_xlsx_row_column_mismatch(1, 3, 2),
                    ops::format_import_conflict_unsupported(
                        DbType::Sqlite,
                        ImportConflictMode::Upsert,
                    ),
                    ops::format_import_empty_header(1),
                    ops::format_import_duplicate_header("id"),
                    ops::format_import_unknown_columns(&["a", "b"]),
                    ops::format_import_row_column_mismatch(2, 4, 3),
                    ops::format_csv_header_parse_failed("err"),
                    ops::format_csv_row_parse_failed(3, "err"),
                    ops::format_csv_row_column_mismatch(1, 3, 2),
                    ops::format_json_import_parse_failed("eof"),
                    ops::format_json_element_not_object(1),
                    ops::format_json_record_field_mismatch(2, 1, 2),
                    ops::format_oracle_table_storage_not_found("ORDERS"),
                    ops::format_db_unsupported_object_kind(
                        DbType::Sqlite,
                        SchemaObjectKind::Procedure,
                    ),
                    ops::format_db_unsupported_object_source(
                        DbType::Sqlite,
                        SchemaObjectKind::Trigger,
                    ),
                    ops::format_db_unsupported_create_object(
                        DbType::Sqlite,
                        SchemaObjectKind::Function,
                    ),
                    ops::format_invalid_mssql_param_name("@bad; DROP TABLE x"),
                    ops::format_invalid_routine_identifier("empty"),
                    ops::format_table_design_unsupported(DbType::ClickHouse),
                    ops::format_empty_string_non_char_column("age", "INTEGER"),
                ];

                for s in samples {
                    assert!(!s.trim().is_empty(), "empty formatted string for {loc:?}");
                    if loc == Locale::En {
                        assert!(!contains_cjk(&s), "English formatter leaked CJK: {s}");
                    }
                }
            });
        }
    }
}
