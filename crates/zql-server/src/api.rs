use crate::auth::{CSRF_HEADER_NAME, ServerMode};
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
mod files;
use files::*;
mod schema;
use schema::*;
pub(crate) mod migration;
use migration::*;
mod access;
use access::*;
mod backups;
use backups::*;
mod mcp_admin;
use mcp_admin::*;
mod analysis_tools;
use analysis_tools::*;
mod sql_tools;
use sql_tools::*;
mod scheduled;
use scheduled::*;
mod table;
use table::*;
mod restore;
mod workbench;
use chrono::Utc;
use futures::stream::Stream;
use restore::*;
use workbench::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::time::Duration;
use uuid::Uuid;
use zql_core::ConnectionPermission as Perm;
use zql_core::{
    CellValue, ConnectionPermission, ConnectionRequest, DbType, ErrorCode, ExecutionGuard,
    ExportFormat, ScriptEofAction, ScriptTransactionMode, StatementKind, TableQuery, ZqlError,
};
use zql_dialects::{DetailedStatementKind, SqlClassifier, SqlFormatter, SqlSplitter};
use zql_engine::{
    DataChangeBatch, QueryExportRequest, SqlExecuteRequest, SqlPageRequest, SqlScriptRequest,
    TableDataRequest, TableExportRequest, TestConnectionRequest,
};
use zql_ops::{
    BackendEvent, BackupStorageRegistry, DirectMigrationRequest, ExportArtifactRequest,
    ImportArtifactRequest, MigrationAssessRequest, OperationKind, ScheduledQueryCreateRequest,
    VerificationLevel,
};
use zql_store::{AuditLogQuery, BackupTaskRequest, SqlFileExecutionRecord, StorageProfileRequest};

use crate::auth::{
    ApiError, ApiResult, AuthContext, AuthMode, SESSION_COOKIE_NAME, ServerState,
    extract_production_confirmation, extract_source_production_confirmation, resolve_auth_context,
};
use crate::i18n::api::{
    ApiMsg, format_driver_import_invalid_base64, format_driver_overview_probe_failed,
    format_driver_staging_dir_failed, format_driver_staging_write_failed,
    format_login_rate_limited, format_read_upload_stream_failed,
    format_serialize_driver_overview_failed, format_serialize_driver_state_failed,
    format_sql_script_op_title, format_unsupported_export_format,
};
use crate::i18n::with_locale_async;
use crate::lifecycle::SERVER_VERSION;
use base64::Engine;
use std::fs;
use std::path::Path as FsPath;
use zql_core::i18n::{Locale, current_locale, with_locale};

pub const API_VERSION: u32 = 1;

pub fn api_router() -> Router<ServerState> {
    Router::new()
        // System & Auth
        .route("/api/system/info", get(get_system_info))
        .route(
            "/api/preferences",
            get(get_preferences).put(put_preferences),
        )
        .route("/api/system/drivers", get(get_system_drivers))
        .route("/api/system/drivers/install", post(post_system_driver_install))
        .route(
            "/api/system/drivers/import",
            post(post_system_driver_import)
                .layer(axum::extract::DefaultBodyLimit::max(180 * 1024 * 1024)),
        )
        .route(
            "/api/system/drivers/jre/import",
            post(post_system_jre_import).layer(axum::extract::DefaultBodyLimit::max(
                zql_engine::drivers::components::MAX_JRE_ARCHIVE_BYTES as usize,
            )),
        )
        .route("/api/auth/status", get(get_auth_status))
        .route("/api/auth/whoami", get(get_whoami))
        .route("/api/auth/login", post(post_login))
        .route("/api/auth/logout", post(post_logout))
        // Admin & Token Management (PAT-blocked)
        .route("/api/tokens", get(list_my_tokens).post(create_my_token))
        .route("/api/tokens/{id}", delete(revoke_my_token))
        .route("/api/admin/users", get(list_admin_users).post(create_user))
        .route(
            "/api/admin/users/{id}",
            delete(delete_user).put(update_user),
        )
        .route("/api/admin/access/groups", get(groups).post(create_group))
        .route(
            "/api/admin/access/groups/{id}",
            delete(delete_group).put(update_group),
        )
        .route("/api/admin/access/templates", get(templates))
        .route(
            "/api/admin/access/connections/{id}",
            get(policy).put(save_policy),
        )
        .route("/api/access/me", get(my_permissions))
        .route("/api/admin/tokens", get(admin_tokens))
        .route("/api/admin/tokens/{id}", delete(admin_revoke_token))
        .route("/api/tokens/connections", get(token_connections))
        .route(
            "/api/tokens/{id}/connections",
            axum::routing::put(change_token_scope),
        )
        .route("/api/mcp/config", get(mcp_config).put(update_mcp_config))
        .route("/api/mcp/status", axum::routing::put(mcp_status))
        .route("/api/mcp/agents", post(create_agent))
        .route(
            "/api/mcp/agents/{id}",
            delete(delete_agent).put(update_agent),
        )
        .route("/api/mcp/agents/{id}/rotate-key", post(rotate_agent))
        .route("/api/admin/mcp/settings", get(get_admin_mcp_settings))
        .route("/api/audit", get(get_audit_logs))
        .route("/api/audit/alerts/status", get(alert_status))
        .route("/api/audit/alerts/test", post(test_alert))
        .route("/api/audit/facets", get(get_audit_facets))
        .route("/api/audit/{id}", get(get_audit_entry))
        .route("/api/audit/{id}/detail", get(get_audit_detail))
        .route("/api/audit/chain", get(get_audit_verification))
        .route("/api/audit/export", get(get_audit_export))
        .route(
            "/api/storage-profiles",
            get(get_storage_profiles).post(post_storage_profile),
        )
        .route(
            "/api/storage-profiles/{id}",
            get(get_storage_profile)
                .put(update_storage_profile)
                .delete(delete_storage_profile),
        )
        .route("/api/storage-profiles/test", post(test_storage_draft))
        .route(
            "/api/admin/connection-pool-settings",
            get(pool_settings).put(update_pool_settings),
        )
        .route(
            "/api/settings/remote-pool",
            get(pool_settings).put(update_pool_settings),
        )
        .route(
            "/api/admin/connections/archive/export",
            post(post_connections_archive_export),
        )
        .route(
            "/api/admin/connections/archive/import",
            post(post_connections_archive_import),
        )
        .route(
            "/api/storage-profiles/{id}/test",
            post(test_storage_profile),
        )
        .route(
            "/api/restores/uploads",
            post(post_restore_upload).layer(axum::extract::DefaultBodyLimit::max(64 * 1024 * 1024)),
        )
        .route("/api/restores/preflight", post(post_restore_preflight))
        .route(
            "/api/restores",
            get(get_restore_jobs).post(post_restore_start),
        )
        .route("/api/restores/{id}", get(get_restore_job))
        .route("/api/restores/{id}/cancel", post(cancel_restore))
        .route(
            "/api/migrations",
            get(get_migration_jobs).post(post_migration_direct),
        )
        .route("/api/migrations/dialects", get(get_migration_dialects))
        .route("/api/migrations/jobs", get(job_page).post(start_migration))
        .route("/api/migrations/jobs/{id}/cancel", post(cancel_migration))
        .route(
            "/api/migrations/plans/{token}/tables/{table}",
            get(plan_table),
        )
        .route("/api/migrations/plans/{token}/ddl", get(plan_ddl))
        .route(
            "/api/migrations/artifacts/upload",
            post(package_upload).layer(axum::extract::DefaultBodyLimit::max(128 * 1024 * 1024)),
        )
        .route(
            "/api/migrations/artifacts/from-storage",
            post(package_storage),
        )
        .route(
            "/api/migrations/artifacts/{id}/download",
            get(package_download),
        )
        .route("/api/migrations/jobs/{id}", get(job_detail))
        .route("/api/migrations/jobs/{id}/items", get(get_migration_items))
        .route(
            "/api/migrations/jobs/{id}/retry-failed",
            post(post_migration_retry),
        )
        .route(
            "/api/migrations/jobs/{id}/verify",
            post(post_migration_verify),
        )
        .route(
            "/api/migrations/jobs/{id}/verify/report.md",
            get(get_migration_report),
        )
        .route(
            "/api/migrations/supported-dialects",
            get(get_migration_dialects),
        )
        .route("/api/migrations/assess", post(post_migration_assess))
        .route("/api/migrations/export", post(post_migration_export))
        .route("/api/migrations/import", post(post_migration_import))
        .route("/api/migrations/artifacts", get(get_migration_artifacts))
        .route(
            "/api/migrations/artifacts/{id}",
            get(get_migration_artifact).delete(package_delete),
        )
        .route("/api/migrations/{id}", get(get_migration_job))
        .route("/api/migrations/{id}/items", get(get_migration_items))
        .route("/api/migrations/{id}/retry", post(post_migration_retry))
        .route("/api/migrations/{id}/verify", post(post_migration_verify))
        .route("/api/migrations/{id}/report", get(get_migration_report))
        // Operations compatibility endpoints
        .route("/api/native-tools", get(get_native_tools))
        .route("/api/backups", get(get_backup_tasks).post(post_backup_task))
        .route("/api/backups/preview-cron", post(post_backup_cron_preview))
        .route("/api/backups/page", get(backup_task_page))
        .route("/api/backups/history", get(connection_history))
        .route("/api/backups/history/{hid}", delete(delete_history_by_id))
        .route(
            "/api/backups/{id}",
            delete(delete_backup_task).put(update_backup_task),
        )
        .route(
            "/api/backups/{id}/enabled",
            axum::routing::patch(toggle_backup_task),
        )
        .route("/api/backups/{id}/download", get(download_latest))
        .route("/api/backups/{id}/history/{hid}", delete(delete_history))
        .route(
            "/api/backups/{id}/history/{hid}/download",
            get(download_history),
        )
        .route(
            "/api/backups/{id}/history/{hid}/verify",
            post(verify_history),
        )
        .route(
            "/api/backups/{id}/history/{hid}/cancel",
            post(cancel_history),
        )
        .route(
            "/api/backups/{id}/history/{hid}/retry-upload",
            post(retry_history),
        )
        .route(
            "/api/metadata/{conn_id}/backup-targets/namespaces",
            get(backup_targets),
        )
        .route(
            "/api/metadata/{conn_id}/backup-targets/tables",
            get(backup_targets),
        )
        .route("/api/backups/{id}/run", post(post_backup_run))
        .route("/api/backups/{id}/prune", post(post_backup_prune))
        .route("/api/backups/{id}/history", get(get_backup_history))
        .route(
            "/api/scheduled-queries",
            get(get_scheduled_queries).post(post_scheduled_query),
        )
        .route(
            "/api/scheduled-queries/{id}",
            delete(delete_scheduled_query).put(update_scheduled_query),
        )
        .route(
            "/api/scheduled-queries/{id}/enabled",
            axum::routing::patch(toggle_scheduled_query),
        )
        .route(
            "/api/scheduled-queries/{id}/cancel",
            post(cancel_scheduled_query),
        )
        .route(
            "/api/scheduled-queries/active",
            get(active_scheduled_queries),
        )
        .route(
            "/api/scheduled-queries/stream",
            get(stream_active_operations),
        )
        .route(
            "/api/scheduled-queries/{id}/runs/{run_id}/download",
            get(download_scheduled_query),
        )
        .route(
            "/api/scheduled-queries/{id}/run",
            post(post_scheduled_query_run),
        )
        .route(
            "/api/scheduled-queries/runs",
            get(get_scheduled_query_runs_for_connection),
        )
        .route(
            "/api/scheduled-queries/{id}/runs",
            get(get_scheduled_query_runs),
        )
        .route("/api/data/search", post(search_data))
        .route("/api/data/transfer", post(transfer_data))
        .route("/api/data/transfer/prepare", post(prepare_transfer_data))
        .route("/api/schema-diff/data", post(compare_data))
        .route("/api/schema-snapshots/capture", post(capture_snapshot))
        .route("/api/schema-snapshots/{id}/drift", get(snapshot_drift))
        .route(
            "/api/schema-snapshots/targets",
            get(snapshot_targets).post(save_snapshot_target),
        )
        .route(
            "/api/schema-snapshots/targets/{id}",
            delete(delete_snapshot_target),
        )
        .route("/api/schema-diff", post(post_schema_diff))
        .route(
            "/api/schema-snapshots",
            get(get_schema_snapshots).post(post_schema_snapshot),
        )
        .route("/api/schema-snapshots/{id}", delete(delete_schema_snapshot))
        // Connections & Pools
        .route(
            "/api/connections",
            get(list_connections).post(create_connection),
        )
        .route("/api/connections/pools", get(get_pool_overview))
        .route("/api/connections/pools/reap", post(post_reap_pools))
        .route("/api/connections/test", post(test_draft_connection))
        .route(
            "/api/connections/{id}",
            get(get_connection)
                .put(update_connection)
                .delete(delete_connection),
        )
        .route("/api/connections/{id}/test", post(test_saved_connection))
        .route("/api/connections/{id}/server-info", get(get_server_info))
        .route("/api/connections/{id}/capabilities", get(get_capabilities))
        .route("/api/connections/{id}/pool", delete(evict_pool))
        // SQL Execution, Explain, Format, Cancel
        .route("/api/sql/parameters", post(parse_parameters))
        .route("/api/sql/query-page", post(query_page))
        .route("/api/sql/history", get(history))
        .route("/api/sql/history/stats", get(history_stats))
        .route("/api/sql-snippets", get(list_snippets).post(create_snippet))
        .route(
            "/api/sql-snippets/{id}",
            delete(delete_snippet).put(update_snippet),
        )
        .route("/api/sql-snippets/{id}/use", post(use_snippet))
        .route("/api/sessions", get(sessions))
        .route("/api/sessions/{session_id}/kill", post(kill_session))
        .route("/api/sql/query", post(post_sql_query))
        .route("/api/sql/execute", post(post_sql_execute))
        .route("/api/sql/execute-multi", post(post_sql_execute_multi))
        .route("/api/sql/execute-script", post(post_sql_execute_script))
        .route("/api/sql/explain", post(post_sql_explain))
        .route("/api/sql/format", post(post_sql_format))
        .route("/api/sql/cancel", post(post_sql_cancel_body))
        .route(
            "/api/sql/executions/{id}/cancel",
            post(post_sql_cancel_path),
        )
        // Manual Transactions
        .route("/api/sql/transactions", post(post_tx_begin))
        .route("/api/sql/transactions/active", get(get_tx_active))
        .route("/api/sql/transactions/{id}/execute", post(post_tx_execute))
        .route(
            "/api/sql/transactions/{id}/query-page",
            post(post_tx_query_page),
        )
        .route("/api/sql/transactions/{id}/commit", post(post_tx_commit))
        .route(
            "/api/sql/transactions/{id}/rollback",
            post(post_tx_rollback),
        )
        // Background SQL Scripts
        .route("/api/sql-file-executions", get(list_files))
        .route(
            "/api/sql-file-executions/{id}/command-log",
            get(command_log),
        )
        .route("/api/sql-file-executions/{id}/start", post(start_file))
        .route(
            "/api/sql-file-executions/uploads",
            post(upload_sql_file).layer(axum::extract::DefaultBodyLimit::max(512 * 1024 * 1024)),
        )
        .route(
            "/api/sql-file-executions/csv-imports",
            post(upload_import_file::<1>)
                .layer(axum::extract::DefaultBodyLimit::max(16 * 1024 * 1024)),
        )
        .route(
            "/api/sql-file-executions/xlsx-imports",
            post(upload_import_file::<2>)
                .layer(axum::extract::DefaultBodyLimit::max(16 * 1024 * 1024)),
        )
        .route(
            "/api/sql-file-executions/commands",
            post(post_command_window),
        )
        .route("/api/sql-file-executions/scripts", post(post_script_submit))
        .route("/api/sql-file-executions/{id}", get(get_script_status))
        .route(
            "/api/sql-file-executions/{id}/cancel",
            post(post_script_cancel),
        )
        // Metadata
        .route("/api/metadata/{conn_id}", get(get_metadata_overview))
        .route(
            "/api/metadata/{conn_id}/namespaces",
            get(get_metadata_namespaces),
        )
        .route(
            "/api/metadata/{conn_id}/invalidate",
            post(post_metadata_invalidate),
        )
        .route("/api/metadata/{conn_id}/objects", get(get_metadata_objects))
        .route(
            "/api/metadata/{conn_id}/objects/complete",
            get(get_metadata_complete_catalog),
        )
        .route(
            "/api/metadata/{conn_id}/objects/remarks",
            get(get_metadata_object_remarks),
        )
        .route(
            "/api/metadata/{conn_id}/objects/detail",
            get(get_metadata_detail),
        )
        .route(
            "/api/metadata/{conn_id}/objects/structure",
            get(get_metadata_structure),
        )
        .route(
            "/api/metadata/{conn_id}/objects/columns",
            get(get_metadata_columns),
        )
        .route(
            "/api/metadata/{conn_id}/objects/relations",
            get(get_metadata_relations),
        )
        .route(
            "/api/metadata/{conn_id}/objects/design/preview",
            post(change_design::<false>),
        )
        .route(
            "/api/metadata/{conn_id}/objects/design/execute",
            post(change_design::<true>),
        )
        .route(
            "/api/metadata/{conn_id}/tables/lifecycle/preview",
            post(table_lifecycle::<false>),
        )
        .route(
            "/api/metadata/{conn_id}/tables/lifecycle/execute",
            post(table_lifecycle::<true>),
        )
        .route(
            "/api/metadata/{conn_id}/schema-objects/lifecycle/preview",
            post(object_lifecycle::<false>),
        )
        .route(
            "/api/metadata/{conn_id}/schema-objects/lifecycle/execute",
            post(object_lifecycle::<true>),
        )
        .route(
            "/api/metadata/{conn_id}/table-properties/preview",
            post(change_properties::<false>),
        )
        .route(
            "/api/metadata/{conn_id}/table-properties/execute",
            post(change_properties::<true>),
        )
        .route(
            "/api/metadata/{conn_id}/schema-objects",
            get(schema_objects),
        )
        .route(
            "/api/metadata/{conn_id}/schema-objects/detail",
            get(object_detail),
        )
        .route(
            "/api/metadata/{conn_id}/schema-objects/template",
            get(object_template),
        )
        .route(
            "/api/metadata/{conn_id}/schema-objects/invoke",
            post(invoke_routine::<false>),
        )
        .route(
            "/api/metadata/{conn_id}/schema-objects/invoke-background",
            post(invoke_routine::<true>),
        )
        .route(
            "/api/metadata/{conn_id}/schema-export/candidates",
            get(export_candidates),
        )
        .route("/api/metadata/{conn_id}/schema-export", post(export_schema))
        .route(
            "/api/metadata/{conn_id}/objects/row-count",
            get(get_metadata_row_count),
        )
        .route("/api/metadata/{conn_id}/objects/ddl", get(get_metadata_ddl))
        .route("/api/metadata/{conn_id}/search", get(get_metadata_search))
        .route(
            "/api/metadata/{conn_id}/completion-catalog",
            get(get_metadata_completion_catalog),
        )
        .route(
            "/api/metadata/{conn_id}/table-properties",
            get(get_metadata_table_properties),
        )
        .route(
            "/api/metadata/{conn_id}/oracle-storage",
            get(get_metadata_oracle_storage),
        )
        // Exports (all 6 formats)
        .route("/api/sql/export", post(post_sql_export))
        .route("/api/data/table", get(get_table_data).post(post_table_data))
        .route("/api/data/table/query", post(query_table_data))
        .route("/api/data/table/browse", post(post_table_data))
        .route("/api/data/count", get(get_table_row_count))
        .route("/api/data/preview", post(post_data_preview))
        .route("/api/data/commit", post(post_data_commit))
        .route("/api/data/conflict-row", post(post_data_conflict_row))
        .route("/api/data/table/export", post(post_table_export))
        .route(
            "/api/data/table/import",
            post(post_table_import).layer(axum::extract::DefaultBodyLimit::max(24 * 1024 * 1024)),
        )
        // Active Background Operations + SSE stream
        .route("/api/operations/active", get(get_all_active_operations))
        .route("/api/operations/stream", get(stream_active_operations))
        .route(
            "/api/operations/{op_id}/cancel",
            post(post_cancel_operation),
        )
        .route(
            "/api/restores/operations/active",
            get(get_active_operations),
        )
        .route(
            "/api/restores/operations/stream",
            get(stream_active_operations),
        )
}

// ---------------------------------------------------------------------------
// System & Auth Handlers
// ---------------------------------------------------------------------------

async fn get_system_info(State(state): State<ServerState>) -> ApiResult<Json<Value>> {
    let drivers = state.services.engine.driver_runtime_summary().await?;
    Ok(Json(json!({
        "product": "ZQL",
        "version": SERVER_VERSION,
        "apiVersion": API_VERSION,
        "mode": state.mode.as_str(),
        "authMode": state.auth_mode.as_str(),
        "driverRuntime": drivers,
    })))
}

fn redact_driver_overview_for_non_admin(
    mut overview: zql_core::DriverRuntimeOverview,
) -> zql_core::DriverRuntimeOverview {
    let sensitive_paths: Vec<String> = [
        Some(overview.drivers_dir.clone()),
        Some(overview.agents_dir.clone()),
        Some(overview.jdbc_drivers_dir.clone()),
        Some(overview.managed_jre_dir.clone()),
        overview.java_bin.clone(),
        overview.jdbc_agent_jar.clone(),
    ]
    .into_iter()
    .flatten()
    .filter(|p| !p.is_empty())
    .collect();

    let scrub_text = |text: &mut String| {
        for p in &sensitive_paths {
            if text.contains(p.as_str()) {
                *text = text.replace(p.as_str(), "<redacted>");
            }
        }
    };

    overview.drivers_dir = "<redacted>".to_string();
    overview.agents_dir = "<redacted>".to_string();
    overview.jdbc_drivers_dir = "<redacted>".to_string();
    overview.managed_jre_dir = "<redacted>".to_string();
    overview.java_bin = overview.java_bin.map(|_| "<redacted>".to_string());
    overview.jdbc_agent_jar = overview.jdbc_agent_jar.map(|p| {
        FsPath::new(&p)
            .file_name()
            .and_then(|n| n.to_str())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| "<redacted>".to_string())
    });
    for entry in &mut overview.entries {
        if let Some(ref raw_agent_path) = entry.external_agent_path
            && !raw_agent_path.is_empty()
        {
            entry.summary = entry.summary.replace(raw_agent_path.as_str(), "<redacted>");
            if let Some(ref mut hint) = entry.action_hint {
                *hint = hint.replace(raw_agent_path.as_str(), "<redacted>");
            }
        }
        entry.external_agent_path = entry.external_agent_path.take().map(|p| {
            FsPath::new(&p)
                .file_name()
                .and_then(|n| n.to_str())
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| "<redacted>".to_string())
        });
        scrub_text(&mut entry.summary);
        if let Some(ref mut hint) = entry.action_hint {
            scrub_text(hint);
        }
    }
    overview
}

async fn get_system_drivers(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    let engine = state.services.engine.clone();
    let req_locale = current_locale();
    let overview =
        tokio::task::spawn_blocking(move || with_locale(req_locale, || engine.driver_overview()))
            .await
            .map_err(|err| ZqlError::internal(format_driver_overview_probe_failed(err)))?;
    let overview = if ctx.is_admin() {
        overview
    } else {
        redact_driver_overview_for_non_admin(overview)
    };
    Ok(Json(serde_json::to_value(overview).map_err(|e| {
        ZqlError::internal(format_serialize_driver_overview_failed(e))
    })?))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SystemDriverImportRequest {
    db_type: DbType,
    file_name: String,
    content_base64: String,
    expected_sha256: Option<String>,
}

fn validate_driver_jar_filename(raw: &str) -> Result<&str, ZqlError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 128
        || trimmed.starts_with('.')
        || trimmed.contains("..")
        || trimmed.contains(['/', '\\', '\0'])
        || !trimmed.to_ascii_lowercase().ends_with(".jar")
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        || trimmed.to_ascii_lowercase().starts_with("zql-jdbc-agent")
    {
        return Err(ZqlError::bad_request(ApiMsg::DriverImportInvalidJar.text()));
    }
    Ok(trimmed)
}

/// Import a vendor JDBC JAR through the API without requiring the caller to
/// know or modify `<ZQL_HOME>/drivers/jdbc`.
async fn post_system_driver_import(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(req): Json<SystemDriverImportRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_authenticated()?;
    ctx.require_non_pat()?;
    ctx.require_admin()?;

    let file_name = validate_driver_jar_filename(&req.file_name)?.to_string();
    let drivers_root = state.services.engine.store.home().drivers_dir();
    let content_base64 = req.content_base64;
    let db_type = req.db_type;
    let expected_sha256 = req.expected_sha256;
    let file_name_for_task = file_name.clone();

    let (imported, bytes_len, incoming_sha256) = state
        .run_blocking(move || {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(content_base64.trim())
                .map_err(|err| ZqlError::bad_request(format_driver_import_invalid_base64(err)))?;
            const MAX_IMPORT_BYTES: usize = 128 * 1024 * 1024;
            const MAX_JDBC_JARS: usize = 64;
            const MAX_JDBC_DIR_TOTAL_BYTES: u64 = 512 * 1024 * 1024;

            if bytes.is_empty() {
                return Err(ZqlError::bad_request(ApiMsg::DriverImportInvalidJar.text()));
            }
            if bytes.len() > MAX_IMPORT_BYTES {
                return Err(ZqlError::new(
                    413,
                    ErrorCode::ArtifactFileMissing,
                    ApiMsg::DriverImportTooLarge.text(),
                ));
            }

            let incoming_sha256 = format!("{:x}", Sha256::digest(&bytes));
            let jdbc_dir = zql_engine::drivers::components::jdbc_driver_dir(&drivers_root);
            let existing_dest = jdbc_dir.join(&file_name_for_task);

            // Prevent silent overwrite of a different existing JAR and enforce total directory quota.
            if existing_dest.is_file() {
                let existing_sha = zql_engine::drivers::components::sha256_file(&existing_dest)?;
                if !existing_sha.eq_ignore_ascii_case(&incoming_sha256) {
                    return Err(ZqlError::conflict(
                        ErrorCode::AccessDenied,
                        ApiMsg::DriverImportAlreadyExistsDifferent.text(),
                    ));
                }
            } else if jdbc_dir.is_dir() {
                let mut jar_count: usize = 0;
                let mut total_bytes: u64 = 0;
                if let Ok(entries) = fs::read_dir(&jdbc_dir) {
                    for entry in entries.flatten() {
                        let p = entry.path();
                        if p.is_file() {
                            jar_count += 1;
                            total_bytes = total_bytes
                                .saturating_add(entry.metadata().map(|m| m.len()).unwrap_or(0));
                        }
                    }
                }
                if jar_count >= MAX_JDBC_JARS
                    || total_bytes.saturating_add(bytes.len() as u64) > MAX_JDBC_DIR_TOTAL_BYTES
                {
                    return Err(ZqlError::new(
                        413,
                        ErrorCode::AccessDenied,
                        ApiMsg::DriverImportQuotaExceeded.text(),
                    ));
                }
            }

            let staging = zql_engine::drivers::components::staging_dir(&drivers_root);
            let staged_dir = staging.join(Uuid::new_v4().to_string());
            fs::create_dir_all(&staged_dir)
                .map_err(|err| ZqlError::internal(format_driver_staging_dir_failed(err)))?;
            let staged = staged_dir.join(&file_name_for_task);
            let bytes_len = bytes.len();
            if let Err(err) = fs::write(&staged, &bytes) {
                let _ = fs::remove_dir_all(&staged_dir);
                return Err(ZqlError::internal(format_driver_staging_write_failed(err)));
            }
            let result = zql_engine::drivers::components::import_jdbc_jar(
                &staged,
                &drivers_root,
                db_type,
                expected_sha256.as_deref(),
            );
            let _ = fs::remove_dir_all(&staged_dir);
            let imported = result?;
            Ok((imported, bytes_len, incoming_sha256))
        })
        .await?;

    let _ = crate::security::append_audit_with_context(
        &state.services.store,
        zql_store::NewAuditEvent {
            actor: ctx.actor,
            action: "DRIVER_JAR_IMPORT".into(),
            connection_id: None,
            target: Some(format!("driver:{}:{}", db_type.code(), file_name)),
            detail: Some(format!(
                "dbType={}, file={}, bytes={}, sha256={}",
                db_type.code(),
                file_name,
                bytes_len,
                incoming_sha256
            )),
            ..Default::default()
        },
    );

    Ok(Json(serde_json::to_value(imported).map_err(|err| {
        ZqlError::internal(format_serialize_driver_state_failed(err))
    })?))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SystemJreImportQuery {
    file_name: Option<String>,
    expected_sha256: Option<String>,
}

fn validate_jre_archive_filename(raw: &str) -> Result<&str, ZqlError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 160
        || trimmed.starts_with('.')
        || trimmed.contains("..")
        || trimmed.contains(['/', '\\', '\0'])
        || !zql_engine::drivers::components::is_supported_jre_archive_name(trimmed)
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
    {
        return Err(ZqlError::bad_request(
            ApiMsg::JreImportInvalidArchive.text(),
        ));
    }
    Ok(trimmed)
}

struct TempStagingDirGuard(std::path::PathBuf);

impl Drop for TempStagingDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Stream-upload a JRE/JDK archive (`.tar.gz`, `.tgz`, or `.zip`) directly to staging and install
/// it into `<ZQL_HOME>/drivers/jre` after verifying Java 17+ execution.
async fn post_system_jre_import(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(query): Query<SystemJreImportQuery>,
    body: Body,
) -> ApiResult<Json<Value>> {
    use futures::StreamExt as _;
    use tokio::io::AsyncWriteExt as _;

    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_authenticated()?;
    ctx.require_non_pat()?;
    ctx.require_admin()?;

    let raw_file_name = query
        .file_name
        .or_else(|| {
            headers
                .get("x-file-name")
                .and_then(|v| v.to_str().ok())
                .map(ToOwned::to_owned)
        })
        .unwrap_or_default();
    let file_name = validate_jre_archive_filename(&raw_file_name)?.to_string();

    let expected_sha256 = query
        .expected_sha256
        .or_else(|| {
            headers
                .get("x-expected-sha256")
                .and_then(|v| v.to_str().ok())
                .map(ToOwned::to_owned)
        })
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());

    let drivers_root = state.services.engine.store.home().drivers_dir();
    let staged_dir = zql_engine::drivers::components::staging_dir(&drivers_root)
        .join(format!("jre-upload-{}", Uuid::new_v4()));
    tokio::fs::create_dir_all(&staged_dir)
        .await
        .map_err(|err| ZqlError::internal(format_driver_staging_dir_failed(err)))?;
    let _cleanup = TempStagingDirGuard(staged_dir.clone());
    let staged_file = staged_dir.join(&file_name);

    let mut open_opts = tokio::fs::OpenOptions::new();
    open_opts.create_new(true).write(true);
    #[cfg(unix)]
    open_opts.mode(0o600);
    let mut file = open_opts
        .open(&staged_file)
        .await
        .map_err(|err| ZqlError::internal(format_driver_staging_write_failed(err)))?;

    let max_bytes = zql_engine::drivers::components::MAX_JRE_ARCHIVE_BYTES;
    let mut hasher = Sha256::new();
    let mut total_bytes: u64 = 0;
    let mut stream = body.into_data_stream();
    while let Some(chunk_res) = stream.next().await {
        let chunk = chunk_res
            .map_err(|err| ZqlError::bad_request(format_read_upload_stream_failed(err)))?;
        total_bytes = total_bytes.saturating_add(chunk.len() as u64);
        if total_bytes > max_bytes {
            drop(file);
            return Err(ZqlError::new(
                413,
                ErrorCode::ArtifactFileMissing,
                ApiMsg::JreImportTooLarge.text(),
            )
            .into());
        }
        hasher.update(&chunk);
        file.write_all(&chunk)
            .await
            .map_err(|err| ZqlError::internal(format_driver_staging_write_failed(err)))?;
    }
    file.sync_all()
        .await
        .map_err(|err| ZqlError::internal(format_driver_staging_write_failed(err)))?;
    drop(file);

    if total_bytes == 0 {
        return Err(ZqlError::bad_request(ApiMsg::JreImportEmpty.text()).into());
    }

    let incoming_sha256 = format!("{:x}", hasher.finalize());
    let imported = state
        .services
        .engine
        .import_jre_archive(staged_file, expected_sha256, None, None)
        .await?;

    let _ = crate::security::append_audit_with_context(
        &state.services.store,
        zql_store::NewAuditEvent {
            actor: ctx.actor,
            action: "DRIVER_JRE_IMPORT".into(),
            connection_id: None,
            target: Some(format!("driver:jre:{file_name}")),
            detail: Some(format!(
                "file={file_name}, bytes={total_bytes}, sha256={incoming_sha256}, version={}",
                imported.version.as_deref().unwrap_or("unknown")
            )),
            ..Default::default()
        },
    );

    Ok(Json(serde_json::to_value(imported).map_err(|err| {
        ZqlError::internal(format_serialize_driver_state_failed(err))
    })?))
}

async fn get_auth_status(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    Ok(Json(json!({
        "mode": state.mode.as_str(),
        "authMode": state.auth_mode.as_str(),
        "enabled": state.auth_mode != AuthMode::Disabled,
        "authenticated": ctx.authenticated,
        "authType": ctx.auth_type,
        "username": ctx.user.as_ref().map(|u| u.username.as_str()),
        "displayName": ctx.user.as_ref().map(|u| u.display_name.as_str()),
        "role": ctx.user.as_ref().map(|u| u.role.as_str()),
        "provider": if state.auth_mode == AuthMode::Disabled { "DISABLED" } else { "LOCAL" },
        "passwordLogin": state.auth_mode != AuthMode::Disabled,
        "loginUrl": None::<&str>,
        "csrfToken": ctx.csrf_token.as_deref(),
        "csrfHeaderName": if ctx.csrf_token.is_some() { Some(CSRF_HEADER_NAME) } else { None::<&str> },
        "redirectLoopbackHost": state.mode == ServerMode::Web,
    })))
}

async fn get_whoami(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    let (token_id, token_name, scope, allowed_ids) = if let Some(ref tok) = ctx.pat {
        let scope_label = if tok.connection_scope.eq_ignore_ascii_case("ALL") {
            "ALL"
        } else {
            "LISTED"
        };
        let ids = if scope_label == "LISTED" {
            Some(tok.connection_ids.clone())
        } else {
            None
        };
        (
            Some(tok.id.clone()),
            Some(tok.name.clone()),
            Some(scope_label),
            ids,
        )
    } else {
        (None, None, None, None)
    };

    Ok(Json(json!({
        "authenticated": ctx.authenticated,
        "authType": ctx.auth_type,
        "username": ctx.user.as_ref().map(|u| u.username.clone()).or_else(|| {
            if state.auth_mode == AuthMode::Disabled {
                Some(ctx.actor.clone())
            } else {
                None
            }
        }),
        "displayName": ctx.user.as_ref().map(|u| u.display_name.clone()),
        "role": ctx.user.as_ref().map(|u| u.role.clone()).or_else(|| {
            if state.auth_mode == AuthMode::Disabled {
                Some("ADMIN".to_string())
            } else {
                None
            }
        }),
        "tokenId": token_id,
        "tokenName": token_name,
        "connectionScope": scope,
        "allowedConnectionIds": allowed_ids,
    })))
}

#[derive(Deserialize)]
struct LoginRequest {
    username: String,
    password: String,
}

fn session_cookie_header(value: &str, max_age_zero: bool, secure: bool) -> String {
    let mut parts = format!("{SESSION_COOKIE_NAME}={value}; HttpOnly; SameSite=Lax; Path=/");
    if max_age_zero {
        parts.push_str("; Max-Age=0");
    }
    if secure {
        parts.push_str("; Secure");
    }
    parts
}

async fn post_login(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(req): Json<LoginRequest>,
) -> ApiResult<Response> {
    if state.auth_mode == AuthMode::Disabled {
        return Err(ApiError(ZqlError::new(
            400,
            ErrorCode::AuthDisabled,
            ApiMsg::AuthNotEnabled.text(),
        )));
    }
    let client_ip = crate::security::current_audit_context()
        .and_then(|c| c.remote_address)
        .unwrap_or_else(|| "unknown".to_string());

    let safe_login_actor: String = req
        .username
        .chars()
        .filter(|c| !c.is_control())
        .take(120)
        .collect();

    if let Err(retry_after) = state.login_limiter.check(&client_ip, &req.username) {
        let _ = crate::security::append_audit_with_context(
            &state.services.store,
            zql_store::NewAuditEvent {
                actor: safe_login_actor,
                action: "AUTH_LOGIN_FAILED".into(),
                target: Some("auth:login".into()),
                detail: Some(format!("rate_limited; retryAfter={retry_after}s")),
                ..Default::default()
            },
        );
        let err = ZqlError::new(
            429,
            ErrorCode::AccessDenied,
            format_login_rate_limited(retry_after),
        );
        let mut resp = (StatusCode::TOO_MANY_REQUESTS, Json(err)).into_response();
        if let Ok(hv) = HeaderValue::from_str(&retry_after.to_string()) {
            resp.headers_mut().insert(header::RETRY_AFTER, hv);
        }
        return Ok(resp);
    }

    let store = state.services.store.clone();
    let auth_username = req.username.clone();
    let auth_password = req.password;
    let user = state
        .run_crypto_blocking(move || store.authenticate_local_user(&auth_username, &auth_password))
        .await
        .inspect_err(|_| {
            state
                .login_limiter
                .record_failure(&client_ip, &req.username);
            let _ = crate::security::append_audit_with_context(
                &state.services.store,
                zql_store::NewAuditEvent {
                    actor: safe_login_actor.clone(),
                    action: "AUTH_LOGIN_FAILED".into(),
                    target: Some("auth:login".into()),
                    ..Default::default()
                },
            );
        })?;

    state
        .login_limiter
        .record_success(&client_ip, &req.username);

    // 销毁既有旧 Session，防御会话固定攻击
    if let Some(old_sid) = crate::auth::extract_cookie(&headers, SESSION_COOKIE_NAME) {
        state.sessions.remove(&old_sid);
    }

    let session = state.sessions.create(&user);
    let _ = crate::security::append_audit_with_context(
        &state.services.store,
        zql_store::NewAuditEvent {
            actor: user.username.clone(),
            action: "AUTH_LOGIN".into(),
            target: Some("auth:login".into()),
            detail: Some(format!("role={}", user.role)),
            ..Default::default()
        },
    );

    let cookie = session_cookie_header(&session.session_id, false, state.cookie_secure);
    let mut resp = Json(json!({
        "authenticated": true,
        "username": user.username,
        "displayName": user.display_name,
        "role": user.role,
        "csrfToken": session.csrf_token,
    }))
    .into_response();
    if let Ok(hv) = HeaderValue::from_str(&cookie) {
        resp.headers_mut().insert(header::SET_COOKIE, hv);
    }
    Ok(resp)
}

async fn post_logout(State(state): State<ServerState>, headers: HeaderMap) -> ApiResult<Response> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    if let Some(sid) = ctx.session_id {
        state.sessions.remove(&sid);
    }
    if ctx.authenticated {
        let _ = crate::security::append_audit_with_context(
            &state.services.store,
            zql_store::NewAuditEvent {
                actor: ctx.actor,
                action: "AUTH_LOGOUT".into(),
                target: Some("auth:logout".into()),
                ..Default::default()
            },
        );
    }
    let mut resp = Json(json!({ "ok": true })).into_response();
    let cookie = session_cookie_header("", true, state.cookie_secure);
    if let Ok(hv) = HeaderValue::from_str(&cookie) {
        resp.headers_mut().insert(header::SET_COOKIE, hv);
    }
    Ok(resp)
}

// ---------------------------------------------------------------------------
// Admin & Token Management (Strictly Blocked for PATs)
// ---------------------------------------------------------------------------

async fn list_my_tokens(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_non_pat()?;
    let Some(user) = ctx.user else {
        return Ok(Json(json!([])));
    };
    let tokens = state.services.store.list_user_access_tokens(user.id)?;
    Ok(Json(json!(
        tokens
            .iter()
            .map(|t| token_view(&user, t))
            .collect::<Vec<_>>()
    )))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateTokenBody {
    name: String,
    #[serde(default)]
    connection_ids: Vec<i64>,
    expires_at: Option<String>,
    expires_in_days: Option<i64>,
    connection_scope: Option<String>,
}

async fn create_my_token(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(body): Json<CreateTokenBody>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_non_pat()?;
    let user = ctx.user.ok_or_else(|| {
        ZqlError::new(
            400,
            ErrorCode::AuthDisabled,
            ApiMsg::PatNotNeededInDesktop.text(),
        )
    })?;
    let scope = body
        .connection_scope
        .unwrap_or_else(|| {
            if body.connection_ids.is_empty() {
                "ALL"
            } else {
                "SELECTED"
            }
            .into()
        })
        .to_ascii_uppercase();
    validate_scope(&state, &user, &scope, &body.connection_ids)?;
    let expires = match (body.expires_in_days, body.expires_at) {
        (Some(days @ 1..=365), None) => {
            Some((Utc::now() + chrono::Duration::days(days)).to_rfc3339())
        }
        (None, Some(s))
            if chrono::DateTime::parse_from_rfc3339(&s).is_ok_and(|v| v > Utc::now()) =>
        {
            Some(s)
        }
        (None, None) => None,
        _ => return Err(ZqlError::bad_request(ApiMsg::TokenExpiryInvalid.text()).into()),
    };
    if body.name.trim().is_empty() || body.name.chars().count() > 120 {
        return Err(ZqlError::bad_request(ApiMsg::TokenNameInvalid.text()).into());
    }
    let created = state.services.store.create_access_token(
        user.id,
        &body.name,
        &scope,
        &body.connection_ids,
        expires.as_deref(),
    )?;
    let _ = crate::security::append_audit_with_context(
        &state.services.store,
        zql_store::NewAuditEvent {
            actor: ctx.actor,
            action: "ACCESS_TOKEN_CREATE".into(),
            target: Some(created.token.id.clone()),
            detail: Some(format!(
                "name={}, scope={}, connections={}",
                created.token.name,
                created.token.connection_scope,
                created.token.connection_ids.len()
            )),
            ..Default::default()
        },
    );
    Ok(Json(json!(created)))
}

async fn revoke_my_token(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_non_pat()?;
    if ctx.auth_type != "DISABLED" {
        let user = ctx.user.as_ref().ok_or_else(|| {
            ZqlError::new(401, ErrorCode::AuthRequired, ApiMsg::LoginRequired.text())
        })?;
        let is_admin = user.role.eq_ignore_ascii_case("ADMIN");
        if !is_admin {
            let owned = state
                .services
                .store
                .list_user_access_tokens(user.id)?
                .into_iter()
                .any(|t| t.id == id);
            if !owned {
                return Err(ApiError(ZqlError::forbidden(
                    ErrorCode::AccessDenied,
                    ApiMsg::CannotRevokeOthersToken.text(),
                )));
            }
        }
    }
    state.services.store.revoke_access_token(&id)?;
    let _ = crate::security::append_audit_with_context(
        &state.services.store,
        zql_store::NewAuditEvent {
            actor: ctx.actor,
            action: "ACCESS_TOKEN_REVOKE".into(),
            target: Some(id),
            detail: Some("scope=self".into()),
            ..Default::default()
        },
    );
    Ok(Json(json!({ "ok": true })))
}

async fn list_admin_users(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_admin()?;
    let users = state.services.store.list_users()?;
    Ok(Json(
        serde_json::to_value(users).unwrap_or_else(|_| json!([])),
    ))
}

async fn get_admin_mcp_settings(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_admin()?;
    let settings = state.get_mcp_settings_cached()?;
    Ok(Json(
        serde_json::to_value(settings).unwrap_or_else(|_| json!({})),
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AuditParams {
    actor: Option<String>,
    action: Option<String>,
    connection_id: Option<i64>,
    keyword: Option<String>,
    from: Option<String>,
    to: Option<String>,
    from_ms: Option<i64>,
    to_ms: Option<i64>,
    page: Option<usize>,
    page_size: Option<usize>,
    offset: Option<usize>,
    limit: Option<usize>,
}

impl AuditParams {
    fn into_query(self) -> ApiResult<AuditLogQuery> {
        let parse = |raw: Option<String>| {
            raw.filter(|s| !s.is_empty())
                .map(|s| {
                    chrono::DateTime::parse_from_rfc3339(&s)
                        .map(|v| v.timestamp_millis())
                        .map_err(|_| ZqlError::bad_request(ApiMsg::AuditDateIso8601Required.text()))
                })
                .transpose()
        };
        Ok(AuditLogQuery {
            actor: self.actor.filter(|s| !s.is_empty()),
            action: self.action.filter(|s| !s.is_empty()),
            connection_id: self.connection_id,
            keyword: self.keyword,
            from_ms: parse(self.from)?.or(self.from_ms),
            to_ms: parse(self.to)?.or(self.to_ms),
            limit: self.limit,
            offset: self.offset,
        })
    }
}

async fn get_audit_logs(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(params): Query<AuditParams>,
) -> ApiResult<Json<Value>> {
    resolve_auth_context(&state, &headers, false)?.require_admin()?;
    let page = params.page.unwrap_or(0);
    let size = params
        .page_size
        .or(params.limit)
        .unwrap_or(100)
        .clamp(1, 4999);
    let mut query = params.into_query()?;
    query.offset = Some(
        query
            .offset
            .unwrap_or_else(|| page.saturating_mul(size))
            .min(i64::MAX as usize),
    );
    query.limit = Some(size + 1);
    let mut entries = state.services.store.query_audit_logs(&query)?;
    let more = entries.len() > size;
    entries.truncate(size);
    Ok(Json(
        json!({"items": entries, "entries": entries, "total": entries.len(),
        "page":page, "pageSize":size, "hasMore":more}),
    ))
}

async fn get_audit_facets(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    resolve_auth_context(&state, &headers, false)?.require_admin()?;
    let (actors, actions) = state.services.store.audit_facets()?;
    Ok(Json(json!({"actors":actors, "actions":actions})))
}

async fn get_audit_entry(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    resolve_auth_context(&state, &headers, false)?.require_admin()?;
    let entry = state
        .services
        .store
        .get_audit_log_by_id(id)?
        .ok_or_else(|| {
            ZqlError::not_found(
                ErrorCode::NotFound,
                zql_store::i18n::StoreMsg::AuditNotFound.text(),
            )
        })?;
    Ok(Json(serde_json::to_value(entry).unwrap_or_else(|_| json!({}))))
}

async fn get_audit_detail(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    resolve_auth_context(&state, &headers, false)?.require_admin()?;
    Ok(Json(
        json!({"detail":state.services.store.audit_detail(id)?}),
    ))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct AuditChainQuery {
    from_id: Option<i64>,
}

async fn get_audit_verification(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(q): Query<AuditChainQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_admin()?;
    let store = state.services.store.clone();
    let from_id = q.from_id;
    let verification = state
        .run_blocking(move || store.verify_audit_chain_from(from_id))
        .await?;
    Ok(Json(
        serde_json::to_value(verification).unwrap_or_else(|_| json!({})),
    ))
}

async fn get_audit_export(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(query): Query<AuditParams>,
) -> ApiResult<Response> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_admin()?;
    let parsed_query = query.into_query()?;
    let store = state.services.store.clone();
    let exported = state
        .run_blocking(move || store.export_audit_csv(&parsed_query))
        .await?;
    let _ = crate::security::append_audit_with_context(
        &state.services.store,
        zql_store::NewAuditEvent {
            actor: ctx.actor,
            action: "AUDIT_EXPORT".into(),
            target: Some("audit:export".into()),
            detail: Some(format!(
                "rows={}, capped={}",
                exported.row_count, exported.capped
            )),
            ..Default::default()
        },
    );
    let mut response = exported.csv_bytes.into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/csv; charset=utf-8"),
    );
    response.headers_mut().insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_static("attachment; filename=\"zql-audit.csv\""),
    );
    if let Ok(rows_hv) = HeaderValue::from_str(&exported.row_count.to_string()) {
        response
            .headers_mut()
            .insert("x-audit-export-rows", rows_hv);
    }
    response.headers_mut().insert(
        "x-audit-export-capped",
        HeaderValue::from_static(if exported.capped { "true" } else { "false" }),
    );
    Ok(response)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ArchiveExportBody {
    passphrase: String,
    connection_ids: Option<Vec<i64>>,
    #[serde(default)]
    include_mcp: bool,
}

async fn post_connections_archive_export(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(req): Json<ArchiveExportBody>,
) -> ApiResult<Response> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_admin()?;
    let options = zql_ops::ConfigArchiveExportOptions {
        connection_ids: req.connection_ids,
        include_mcp: req.include_mcp,
        actor: Some(ctx.actor),
    };
    let services = state.services.clone();
    let passphrase = req.passphrase;
    let archive = state
        .run_crypto_blocking(move || {
            services.export_config_archive_with_options(&passphrase, &options)
        })
        .await?;
    let mut resp = Json(archive).into_response();
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(resp)
}

fn default_include_mcp() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ArchiveImportBody {
    archive: zql_store::EncryptedConfigArchive,
    passphrase: String,
    conflict_strategy: Option<String>,
    #[serde(default)]
    overwrite_existing: Option<bool>,
    #[serde(default = "default_include_mcp")]
    include_mcp: bool,
}

async fn post_connections_archive_import(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(req): Json<ArchiveImportBody>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_admin()?;
    let conflict_strategy = match req.conflict_strategy.as_deref() {
        Some(raw) => raw.parse::<zql_ops::ConfigArchiveConflictStrategy>()?,
        None if req.overwrite_existing == Some(true) => {
            zql_ops::ConfigArchiveConflictStrategy::Overwrite
        }
        None => zql_ops::ConfigArchiveConflictStrategy::Skip,
    };
    let options = zql_ops::ConfigArchiveImportOptions {
        conflict_strategy,
        include_mcp: req.include_mcp,
        actor: Some(ctx.actor),
    };
    let _crypto_permit = state
        .crypto_semaphore
        .clone()
        .acquire_owned()
        .await
        .map_err(|_| ZqlError::internal("Crypto concurrency semaphore closed"))?;
    let summary = state
        .services
        .import_config_archive_with_options(&req.archive, &req.passphrase, &options)
        .await?;
    if summary.mcp_settings_imported || summary.mcp_origins_imported > 0 {
        state.invalidate_mcp_cache();
    }
    Ok(Json(
        serde_json::to_value(summary).unwrap_or_else(|_| json!({})),
    ))
}

async fn get_storage_profiles(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_admin()?;
    let profiles = state.services.store.list_storage_profiles()?;
    Ok(Json(json!(
        profiles.iter().map(storage_response).collect::<Vec<_>>()
    )))
}

async fn post_storage_profile(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(request): Json<StorageProfileRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_admin()?;
    let profile = state.services.store.create_storage_profile(&request)?;
    Ok((StatusCode::CREATED, Json(storage_response(&profile))))
}

async fn get_storage_profile(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_admin()?;
    let profile = state.services.store.get_storage_profile(id)?;
    Ok(Json(storage_response(&profile)))
}

async fn update_storage_profile(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(request): Json<StorageProfileRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_admin()?;
    let profile = state.services.store.update_storage_profile(id, &request)?;
    Ok(Json(storage_response(&profile)))
}

async fn delete_storage_profile(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_admin()?;
    state.services.store.delete_storage_profile(id)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn test_storage_profile(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_admin()?;
    let profile = state.services.store.get_storage_profile(id)?;
    let secrets = state.services.store.get_storage_profile_secrets(id)?;
    let storage = BackupStorageRegistry::for_profile(profile, secrets)?;
    let message = storage.test_connection().await?;
    Ok(Json(json!({ "ok": true, "message": message })))
}

async fn get_migration_dialects(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    Ok(Json(json!({
        "items": state.services.ops.migration.supported_dialects(),
    })))
}

async fn post_migration_direct(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(mut request): Json<DirectMigrationRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_authenticated()?;
    ctx.require_permissions(
        &state.services.store,
        request.source_connection_id,
        &[Perm::Query, Perm::Export],
    )?;
    ctx.require_permissions(
        &state.services.store,
        request.target_connection_id,
        &[Perm::DataWrite, Perm::Ddl],
    )?;
    request.actor = ctx.actor;
    if request.options.production_confirmation.is_none() {
        request.options.production_confirmation = extract_production_confirmation(&headers);
    }
    if request.options.source_production_confirmation.is_none() {
        request.options.source_production_confirmation =
            extract_source_production_confirmation(&headers);
    }
    let source_conn = state
        .services
        .store
        .get_connection(request.source_connection_id)?;
    ExecutionGuard::check_production(
        &source_conn,
        request.options.source_production_confirmation.as_deref(),
    )?;
    let summary = state
        .services
        .ops
        .migration
        .start_direct_migration(request)
        .await?;
    Ok(Json(
        serde_json::to_value(summary).unwrap_or_else(|_| json!({})),
    ))
}

async fn post_migration_export(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(mut request): Json<ExportArtifactRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_admin()?;
    ctx.require_permissions(
        &state.services.store,
        request.source_connection_id,
        &[Perm::Query, Perm::Export],
    )?;
    if request.options.source_production_confirmation.is_none() {
        request.options.source_production_confirmation =
            extract_source_production_confirmation(&headers);
    }
    // Export only reads the source connection: never fall back to `X-Production-Confirmation` (P1-4 / P-01).
    request.options.production_confirmation = None;
    let source_conn = state
        .services
        .store
        .get_connection(request.source_connection_id)?;
    ExecutionGuard::check_production(
        &source_conn,
        request.options.source_production_confirmation.as_deref(),
    )?;
    request.actor = ctx.actor;
    let summary = state
        .services
        .ops
        .migration
        .export_to_artifact(request)
        .await?;
    Ok(Json(
        serde_json::to_value(summary).unwrap_or_else(|_| json!({})),
    ))
}

async fn post_migration_import(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(mut request): Json<ImportArtifactRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_admin()?;
    ctx.require_permissions(
        &state.services.store,
        request.target_connection_id,
        &[Perm::DataWrite, Perm::Ddl],
    )?;
    if request.options.production_confirmation.is_none() {
        request.options.production_confirmation = extract_production_confirmation(&headers);
    }
    request.actor = ctx.actor;
    let summary = state
        .services
        .ops
        .migration
        .import_from_artifact(request)
        .await?;
    Ok(Json(
        serde_json::to_value(summary).unwrap_or_else(|_| json!({})),
    ))
}

async fn get_migration_artifact(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_admin()?;
    let artifact = state.services.ops.migration.get_artifact(id)?;
    Ok(Json(package_view(&artifact)))
}

fn can_access_migration(
    state: &ServerState,
    ctx: &crate::auth::AuthContext,
    job: &zql_store::MigrationJobRecord,
) -> bool {
    if !ctx.authenticated {
        return false;
    }
    if (job.source_artifact_id.is_some() || job.output_artifact_id.is_some()) && !ctx.is_admin() {
        return false;
    }
    if let Some(id) = job.source_connection_id
        && !ctx.has_permissions(&state.services.store, id, &[Perm::Query, Perm::Export])
    {
        return false;
    }
    if let Some(id) = job.target_connection_id
        && !ctx.has_permissions(&state.services.store, id, &[Perm::DataWrite, Perm::Ddl])
    {
        return false;
    }
    true
}

fn check_migration_access(
    state: &ServerState,
    ctx: &crate::auth::AuthContext,
    job: &zql_store::MigrationJobRecord,
) -> zql_core::ZqlResult<()> {
    if job.source_artifact_id.is_some() || job.output_artifact_id.is_some() {
        ctx.require_admin()?;
    }
    if let Some(id) = job.source_connection_id {
        ctx.require_permissions(&state.services.store, id, &[Perm::Query, Perm::Export])?;
    }
    if let Some(id) = job.target_connection_id {
        ctx.require_permissions(&state.services.store, id, &[Perm::DataWrite, Perm::Ddl])?;
    }
    Ok(())
}

async fn get_migration_jobs(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(query): Query<LimitQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    let jobs = state
        .services
        .ops
        .migration
        .list_jobs(query.limit.unwrap_or(100))?;
    let jobs: Vec<_> = jobs
        .into_iter()
        .filter(|job| can_access_migration(&state, &ctx, job))
        .collect();
    Ok(Json(
        serde_json::to_value(jobs).unwrap_or_else(|_| json!([])),
    ))
}

async fn get_migration_job(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    let job = state.services.ops.migration.get_job(id)?;
    check_migration_access(&state, &ctx, &job)?;
    Ok(Json(
        serde_json::to_value(job).unwrap_or_else(|_| json!({})),
    ))
}

async fn get_migration_items(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    let job = state.services.ops.migration.get_job(id)?;
    check_migration_access(&state, &ctx, &job)?;
    let items = state.services.ops.migration.list_job_items(id)?;
    Ok(Json(
        serde_json::to_value(items).unwrap_or_else(|_| json!([])),
    ))
}

async fn post_migration_retry(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    body: Option<Json<Value>>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_authenticated()?;
    let job = state.services.ops.migration.get_job(id)?;
    check_migration_access(&state, &ctx, &job)?;
    let confirmation = |key: &str| {
        body.as_ref().and_then(|v| {
            v[key]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        })
    };
    let source = confirmation("sourceProductionConfirmation")
        .or_else(|| extract_source_production_confirmation(&headers));
    let target = confirmation("targetProductionConfirmation")
        .or_else(|| extract_production_confirmation(&headers));
    let summary = state
        .services
        .ops
        .migration
        .retry_with_confirmations(id, &ctx.actor, source, target)
        .await?;
    Ok(Json(
        serde_json::to_value(summary).unwrap_or_else(|_| json!({})),
    ))
}

async fn post_migration_verify(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(request): Json<MigrationVerifyRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_authenticated()?;
    let job = state.services.ops.migration.get_job(id)?;
    check_migration_access(&state, &ctx, &job)?;
    let level = match request.level.trim().to_ascii_uppercase().as_str() {
        "NONE" => VerificationLevel::None,
        "L1" | "L1_COUNT" => VerificationLevel::L1Count,
        "L2" | "L2_SAMPLED" => VerificationLevel::L2Sampled,
        "L3" | "L3_FULL_HASH" | "L3FULLHASH" => VerificationLevel::L3FullHash,
        _ => {
            return Err(ApiError::from(ZqlError::bad_request(
                ApiMsg::InvalidMigrationVerifyLevel.text(),
            )));
        }
    };
    let report = state.services.ops.migration.verify_job(id, level).await?;
    Ok(Json(
        serde_json::to_value(report).unwrap_or_else(|_| json!({})),
    ))
}

async fn get_migration_report(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Response> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    let job = state.services.ops.migration.get_job(id)?;
    check_migration_access(&state, &ctx, &job)?;
    let report = state.services.ops.migration.generate_markdown_report(id)?;
    let mut response = report.into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/markdown; charset=utf-8"),
    );
    Ok(response)
}

// ---------------------------------------------------------------------------
// Operations compatibility handlers
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BackupTaskQuery {
    connection_id: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LimitQuery {
    limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BackupCronPreviewRequest {
    cron: String,
    #[serde(alias = "zoneId")]
    schedule_zone: Option<String>,
    count: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SchemaSnapshotQuery {
    connection_id: i64,
    schema_name: Option<String>,
    limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SchemaSnapshotCaptureRequest {
    connection_id: i64,
    #[serde(default)]
    schema_name: String,
    label: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScheduledQueryQuery {
    connection_id: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MigrationVerifyRequest {
    #[serde(alias = "verifyLevel")]
    level: String,
}

async fn get_native_tools(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    let mut response = state.services.ops.native_tools.detect_all().await;
    if !ctx.is_admin() {
        for tool in &mut response.tools {
            if let Some(ref raw_path) = tool.resolved_path
                && !raw_path.is_empty()
            {
                tool.message = tool.message.replace(raw_path.as_str(), "<redacted>");
            }
            tool.resolved_path = tool.resolved_path.take().map(|_| "<redacted>".to_string());
        }
    }
    Ok(Json(
        serde_json::to_value(response).unwrap_or_else(|_| json!({})),
    ))
}

async fn post_schema_diff(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(mut request): Json<zql_ops::SchemaDiffCompareRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_authenticated()?;
    ctx.require_permissions(
        &state.services.store,
        request.base.source_connection_id,
        &[Perm::ViewMetadata],
    )?;
    ctx.require_permissions(
        &state.services.store,
        request.base.target_connection_id,
        &[Perm::ViewMetadata],
    )?;
    request.base.actor = Some(ctx.actor);
    let response = state
        .services
        .ops
        .schema_diff
        .compare_with_options(&request.base, &request.options)
        .await?;
    Ok(Json(
        serde_json::to_value(response).unwrap_or_else(|_| json!({})),
    ))
}

async fn get_schema_snapshots(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(query): Query<SchemaSnapshotQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    ctx.require_permissions(
        &state.services.store,
        query.connection_id,
        &[Perm::ViewMetadata],
    )?;
    let snapshots = state.services.ops.snapshots.timeline(
        query.connection_id,
        query.schema_name.as_deref(),
        query.limit.unwrap_or(100).min(200),
    )?;
    Ok(Json(json!(
        snapshots.iter().map(snapshot_summary).collect::<Vec<_>>()
    )))
}

async fn post_schema_snapshot(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(request): Json<SchemaSnapshotCaptureRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_authenticated()?;
    ctx.require_permissions(
        &state.services.store,
        request.connection_id,
        &[Perm::ViewMetadata],
    )?;
    let (snapshot, warnings) = state
        .services
        .ops
        .snapshots
        .capture(
            request.connection_id,
            &request.schema_name,
            request.label.as_deref(),
            &ctx.actor,
        )
        .await?;
    Ok(Json(json!({
        "snapshot": snapshot_summary(&snapshot.snapshot),
        "changed": !snapshot.deduplicated,
        "warnings": warnings,
    })))
}

// ---------------------------------------------------------------------------
// Connections & Pools Handlers
// ---------------------------------------------------------------------------

fn sanitize_connection_profile(
    mut profile: zql_core::ConnectionProfile,
) -> zql_core::ConnectionProfile {
    profile.jdbc_url = zql_engine::sanitize_jdbc_url_for_display(&profile.jdbc_url);
    profile
}

/// Reject connection update, deletion, or pool eviction while any manual transaction
/// or background coordinator task is active on `connection_id` (R-11).
pub(crate) async fn ensure_connection_idle_for_change(
    state: &ServerState,
    connection_id: i64,
) -> zql_core::ZqlResult<()> {
    if state
        .services
        .engine
        .sql
        .has_active_transaction_for_connection(connection_id)
        .await
    {
        return Err(ZqlError::conflict(
            ErrorCode::ConnectionTransactionOpen,
            ApiMsg::ConnectionHasActiveTransaction.text(),
        ));
    }
    if state
        .services
        .ops
        .coordinator
        .has_active_tasks_for_connection(connection_id)
        .await
    {
        return Err(ZqlError::conflict(
            ErrorCode::ConnectionBackgroundBusy,
            ApiMsg::ConnectionHasActiveTasks.text(),
        ));
    }
    Ok(())
}

async fn list_connections(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    let all = state.services.engine.list_connections()?;
    let filtered: Vec<_> = all
        .into_iter()
        .filter(|c| ctx.allows_connection_with_store(&state.services.store, c.id))
        .map(sanitize_connection_profile)
        .collect();
    Ok(Json(
        serde_json::to_value(filtered).unwrap_or_else(|_| json!([])),
    ))
}

async fn get_connection(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.check_any_connection_permission(&state.services.store, id)?;
    let conn = sanitize_connection_profile(state.services.engine.get_connection(id)?);
    let has_saved_password = state
        .services
        .store
        .connection_has_saved_password(id)
        .unwrap_or(false);
    let mut val = serde_json::to_value(conn).unwrap_or_else(|_| json!({}));
    if let Some(obj) = val.as_object_mut() {
        obj.insert("hasSavedPassword".into(), json!(has_saved_password));
    }
    Ok(Json(val))
}

async fn create_connection(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(req): Json<ConnectionRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_connection_admin(&state.services.store, None)?;
    let created = state.services.engine.create_connection(&req, &ctx.actor)?;
    if let Some(ref user) = ctx.user
        && !user.role.eq_ignore_ascii_case("ADMIN")
    {
        state.services.store.set_connection_access_policy(
            created.id,
            "RESTRICTED",
            Some(user.id),
        )?;
    }
    let created = sanitize_connection_profile(created);
    Ok(Json(
        serde_json::to_value(created).unwrap_or_else(|_| json!({})),
    ))
}

async fn update_connection(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(req): Json<ConnectionRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_connection_admin(&state.services.store, Some(id))?;
    ensure_connection_idle_for_change(&state, id).await?;
    let updated = sanitize_connection_profile(
        state
            .services
            .engine
            .update_connection_checked(id, &req, &ctx.actor)
            .await?,
    );
    Ok(Json(
        serde_json::to_value(updated).unwrap_or_else(|_| json!({})),
    ))
}

#[derive(Deserialize, Default)]
struct DeleteConnQuery {
    #[serde(default)]
    force: bool,
}

async fn delete_connection(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Query(q): Query<DeleteConnQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_connection_admin(&state.services.store, Some(id))?;
    ensure_connection_idle_for_change(&state, id).await?;
    state
        .services
        .engine
        .delete_connection(id, q.force, &ctx.actor)
        .await?;
    Ok(Json(json!({ "ok": true })))
}

async fn test_saved_connection(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_permissions(&state.services.store, id, &[Perm::ViewMetadata])?;
    let res = state.services.engine.test_saved_connection(id).await?;
    Ok(Json(json!({
        "ok": res.ok,
        "elapsedMs": res.elapsed_ms,
        "serverInfo": res.server_info,
        "message": res.message,
        "steps": [
            {
                "stage": "connect",
                "ok": res.ok,
                "elapsedMs": res.elapsed_ms,
                "message": res.message,
            }
        ],
    })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DraftConnectionTestRequest {
    #[serde(default)]
    connection_id: Option<i64>,
    #[serde(flatten)]
    base: TestConnectionRequest,
}

async fn test_draft_connection(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(payload): Json<DraftConnectionTestRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    let mut req = payload.base;
    if let Some(cid) = payload.connection_id {
        ctx.require_connection_admin(&state.services.store, Some(cid))?;
        let saved = state.services.store.get_connection(cid)?;
        let secrets = state.services.store.get_connection_secrets(cid)?;
        resolve_connection_draft_test_credentials(&saved, &secrets, &mut req)?;
    } else {
        ctx.require_connection_admin(&state.services.store, None)?;
    }
    let res = state.services.engine.test_draft_connection(&req).await;
    Ok(Json(
        serde_json::to_value(res).unwrap_or_else(|_| json!({})),
    ))
}

async fn get_server_info(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_permissions(&state.services.store, id, &[Perm::ViewMetadata])?;
    let info = state.services.engine.server_info(id).await?;
    Ok(Json(json!({
        "dbType": info.db_type,
        "product": info.product_name,
        "version": info.product_version,
        "productName": info.product_name,
        "productVersion": info.product_version,
        "driverName": info.driver_name,
        "currentSchema": info.current_namespace,
        "currentUser": info.current_user,
    })))
}

async fn get_capabilities(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_permissions(&state.services.store, id, &[Perm::ViewMetadata])?;
    let report = state.services.engine.capability_report(id).await?;
    Ok(Json(
        serde_json::to_value(report).unwrap_or_else(|_| json!({})),
    ))
}

async fn get_pool_overview(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_admin()?;
    let overview = state.services.engine.pool_overview().await;
    Ok(Json(
        serde_json::to_value(overview).unwrap_or_else(|_| json!({})),
    ))
}

async fn evict_pool(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_connection_admin(&state.services.store, Some(id))?;
    ensure_connection_idle_for_change(&state, id).await?;
    let evicted = state.services.engine.close_pool(id, &ctx.actor).await?;
    Ok(Json(json!({ "ok": true, "evicted": evicted })))
}

// ---------------------------------------------------------------------------
// SQL Execution, Explain, Format, Cancel Handlers
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HttpSqlRequest {
    connection_id: i64,
    sql: String,
    schema_name: Option<String>,
    max_rows: Option<usize>,
    page_size: Option<usize>,
    page: Option<usize>,
    offset: Option<usize>,
    query: Option<TableQuery>,
    sort_column: Option<String>,
    sort_direction: Option<String>,
    filters: Option<Vec<ResultFilter>>,
    execution_id: Option<String>,
    timeout_secs: Option<u64>,
    #[serde(default, alias = "parameters", deserialize_with = "decode_parameters")]
    params: Option<HashMap<String, CellValue>>,
    production_confirmation: Option<String>,
    #[serde(default)]
    unscoped_mutation_confirmed: bool,
    #[serde(default)]
    include_extra_result_sets: bool,
}

fn serialize_sql_result_fields<S: serde::ser::SerializeStruct>(
    st: &mut S,
    res: &zql_core::SqlResult,
) -> Result<(), S::Error> {
    st.serialize_field("columns", &res.columns)?;
    st.serialize_field("rows", &res.rows)?;
    st.serialize_field("rowLocators", &res.row_locators)?;
    if !res.edit_pk_columns.is_empty() {
        st.serialize_field("editPkColumns", &res.edit_pk_columns)?;
    }
    st.serialize_field("affectedRows", &res.affected_rows)?;
    st.serialize_field("elapsedMs", &res.elapsed_ms)?;
    st.serialize_field("hasMore", &res.has_more)?;
    st.serialize_field("offset", &res.offset)?;
    st.serialize_field("pageSize", &res.page_size)?;
    st.serialize_field("pageable", &res.pageable)?;
    st.serialize_field("editable", &res.editable)?;
    st.serialize_field("editSchema", &res.edit_schema)?;
    st.serialize_field("editTable", &res.edit_table)?;
    st.serialize_field("warnings", &res.warnings)?;
    st.serialize_field("compilationErrors", &res.compilation_errors)?;
    st.serialize_field("resultSet", &(!res.columns.is_empty()))?;
    st.serialize_field("truncated", &res.has_more)?;
    Ok(())
}

/// Zero-copy JSON serializer for `zql_core::SqlResult` that appends `resultSet` and `truncated`
/// without materializing an intermediate `serde_json::Value` DOM tree.
struct HttpSqlResult<'a>(&'a zql_core::SqlResult);

impl Serialize for HttpSqlResult<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let len = if self.0.edit_pk_columns.is_empty() {
            16
        } else {
            17
        };
        let mut st = serializer.serialize_struct("HttpSqlResult", len)?;
        serialize_sql_result_fields(&mut st, self.0)?;
        st.end()
    }
}

struct HttpMultiSqlResult<'a>(&'a zql_core::MultiSqlResult);

impl Serialize for HttpMultiSqlResult<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let len = if self.0.primary.edit_pk_columns.is_empty() {
            17
        } else {
            18
        };
        let mut st = serializer.serialize_struct("HttpMultiSqlResult", len)?;
        serialize_sql_result_fields(&mut st, &self.0.primary)?;
        st.serialize_field("extraResultSets", &self.0.extra_result_sets)?;
        st.end()
    }
}

struct HttpExplainResult<'a>(&'a zql_engine::ExplainResponse);

impl Serialize for HttpExplainResult<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let len = if self.0.result.edit_pk_columns.is_empty() {
            17
        } else {
            18
        };
        let mut st = serializer.serialize_struct("HttpExplainResult", len)?;
        serialize_sql_result_fields(&mut st, &self.0.result)?;
        st.serialize_field("insights", &self.0.insights)?;
        st.end()
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EmptyStatementResult {
    columns: [(); 0],
    rows: [(); 0],
    affected_rows: i64,
    elapsed_ms: u64,
    result_set: bool,
}

enum StatementResultRef<'a> {
    Present(HttpSqlResult<'a>),
    Empty,
}

impl Serialize for StatementResultRef<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Present(r) => r.serialize(serializer),
            Self::Empty => EmptyStatementResult {
                columns: [],
                rows: [],
                affected_rows: 0,
                elapsed_ms: 0,
                result_set: false,
            }
            .serialize(serializer),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HttpStatementResult<'a> {
    index: usize,
    status: &'a str,
    error_message: &'a Option<String>,
    sql: &'a str,
    start_line: usize,
    end_line: usize,
    result: StatementResultRef<'a>,
}

struct HttpStatementResultList<'a>(&'a [zql_engine::SqlStatementResult]);

impl Serialize for HttpStatementResultList<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
        for s in self.0 {
            let item = HttpStatementResult {
                index: s.index,
                status: &s.status,
                error_message: &s.error,
                sql: &s.sql,
                start_line: s.start_line,
                end_line: s.end_line,
                result: match s.result.as_ref() {
                    Some(r) => StatementResultRef::Present(HttpSqlResult(r)),
                    None => StatementResultRef::Empty,
                },
            };
            seq.serialize_element(&item)?;
        }
        seq.end()
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HttpScriptResponse<'a> {
    status: &'a str,
    elapsed_ms: u64,
    executed_count: usize,
    results: HttpStatementResultList<'a>,
    metadata_changed: bool,
    transaction_message: &'a Option<String>,
    notices: [(); 0],
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HttpTxExecuteResponse<'a> {
    status: &'a str,
    elapsed_ms: u64,
    executed_count: usize,
    results: HttpStatementResultList<'a>,
    metadata_changed: bool,
    transaction_message: Option<()>,
    notices: [(); 0],
    transaction: &'a zql_engine::SqlTransactionInfo,
}

fn required_permissions_for_classification(
    c: &zql_dialects::ClassifiedStatement,
    required: &mut HashSet<ConnectionPermission>,
) {
    match c.kind {
        StatementKind::Query if c.readonly_safe => {
            required.insert(ConnectionPermission::Query);
        }
        StatementKind::Mutation => {
            required.insert(ConnectionPermission::DataWrite);
        }
        StatementKind::Ddl => {
            required.insert(ConnectionPermission::Ddl);
        }
        StatementKind::Unknown => {
            if c.detailed_kind == DetailedStatementKind::TransactionControl {
                required.insert(ConnectionPermission::DataWrite);
            } else {
                required.insert(ConnectionPermission::Ddl);
            }
        }
        StatementKind::Query => {
            // Non-readonly-safe Query (defensive fallback)
            required.insert(ConnectionPermission::DataWrite);
        }
    }
}

/// Enforce RBAC connection permissions matching all statements contained in `sql`, returning the
/// single-pass `ParsedSqlBatch` when `delimiter` is `None` so downstream `SqlService::execute_with_parsed`
/// reuses the parsed AST and classification without redundant `sqlparser` invocations.
fn authorize_sql_parsed(
    state: &ServerState,
    ctx: &AuthContext,
    connection_id: i64,
    sql: &str,
    delimiter: Option<&str>,
) -> zql_core::ZqlResult<Option<zql_dialects::ParsedSqlBatch>> {
    let store = &state.services.store;
    ctx.check_connection_scope(connection_id)?;
    if ctx.auth_type == "DISABLED" {
        return Ok(None);
    }
    // Check baseline RBAC authorization BEFORE probing `get_connection` to avoid 404 vs 403 ID enumeration.
    ctx.check_any_connection_permission(store, connection_id)?;
    let profile = state.services.engine.get_connection(connection_id)?;
    let mut required = HashSet::new();
    let effective_sql = if delimiter.is_none() {
        sql.trim().trim_end_matches(';')
    } else {
        sql
    };
    if effective_sql.trim().is_empty() {
        required.insert(ConnectionPermission::Query);
        ctx.require_permissions(
            store,
            connection_id,
            &required.into_iter().collect::<Vec<_>>(),
        )?;
        return Ok(None);
    }
    let batch = SqlClassifier::parse_batch(effective_sql, profile.db_type, delimiter);
    if batch.statements.is_empty() {
        required.insert(ConnectionPermission::Query);
    } else {
        for st in &batch.statements {
            required_permissions_for_classification(&st.classified, &mut required);
        }
        required_permissions_for_classification(&batch.merged, &mut required);
    }
    ctx.require_permissions(
        store,
        connection_id,
        &required.into_iter().collect::<Vec<_>>(),
    )?;
    Ok(delimiter.is_none().then_some(batch))
}

/// Enforce RBAC connection permissions matching all statements contained in `sql`.
fn authorize_sql(
    state: &ServerState,
    ctx: &AuthContext,
    connection_id: i64,
    sql: &str,
    delimiter: Option<&str>,
) -> zql_core::ZqlResult<()> {
    authorize_sql_parsed(state, ctx, connection_id, sql, delimiter).map(|_| ())
}

async fn post_sql_query(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(req): Json<HttpSqlRequest>,
) -> ApiResult<Response> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_permissions(&state.services.store, req.connection_id, &[Perm::Query])?;
    let prod_confirm = req
        .production_confirmation
        .or_else(|| extract_production_confirmation(&headers));
    let scoped_exec_id = req.execution_id.as_deref().map(|id| ctx.execution_key(id));
    let _exec_guard =
        state.track_execution(scoped_exec_id.as_deref(), req.connection_id, &ctx.actor);

    let result = if req.offset.is_some() || req.page.is_some() || req.query.is_some() {
        let page_size = req
            .page_size
            .or(req.max_rows)
            .unwrap_or(200)
            .clamp(1, zql_engine::sql::HARD_SQL_MAX_ROWS);
        let offset = req
            .offset
            .unwrap_or_else(|| req.page.unwrap_or(0).saturating_mul(page_size));
        state
            .services
            .engine
            .sql
            .query_page(&SqlPageRequest {
                connection_id: req.connection_id,
                sql: req.sql,
                schema_name: req.schema_name,
                offset,
                page_size,
                query: req.query.unwrap_or_default(),
                params: req.params,
                execution_id: scoped_exec_id,
                production_confirmation: prod_confirm,
                actor: Some(ctx.actor),
            })
            .await?
    } else {
        state
            .services
            .engine
            .sql
            .execute(
                &SqlExecuteRequest {
                    connection_id: req.connection_id,
                    sql: req.sql,
                    schema_name: req.schema_name,
                    max_rows: req.max_rows.or(req.page_size),
                    timeout_secs: req.timeout_secs,
                    execution_id: scoped_exec_id,
                    params: req.params,
                    production_confirmation: prod_confirm,
                    unscoped_mutation_confirmed: false,
                    actor: Some(ctx.actor),
                },
                true,
            )
            .await?
    };

    Ok(Json(HttpSqlResult(&result)).into_response())
}

async fn post_sql_execute(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(req): Json<HttpSqlRequest>,
) -> ApiResult<Response> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    let pre_parsed = authorize_sql_parsed(&state, &ctx, req.connection_id, &req.sql, None)?;
    let prod_confirm = req
        .production_confirmation
        .or_else(|| extract_production_confirmation(&headers));
    let scoped_exec_id = req.execution_id.as_deref().map(|id| ctx.execution_key(id));
    let _exec_guard =
        state.track_execution(scoped_exec_id.as_deref(), req.connection_id, &ctx.actor);

    let exec_req = SqlExecuteRequest {
        connection_id: req.connection_id,
        sql: req.sql,
        schema_name: req.schema_name,
        max_rows: req.max_rows.or(req.page_size),
        timeout_secs: req.timeout_secs,
        execution_id: scoped_exec_id,
        params: req.params,
        production_confirmation: prod_confirm,
        unscoped_mutation_confirmed: req.unscoped_mutation_confirmed,
        actor: Some(ctx.actor),
    };

    if req.include_extra_result_sets {
        let multi = state
            .services
            .engine
            .sql
            .execute_multi(&exec_req, false)
            .await?;
        return Ok(Json(HttpMultiSqlResult(&multi)).into_response());
    }

    let result = state
        .services
        .engine
        .sql
        .execute_with_parsed(&exec_req, false, pre_parsed)
        .await?;

    Ok(Json(HttpSqlResult(&result)).into_response())
}

async fn post_sql_execute_multi(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(req): Json<HttpSqlRequest>,
) -> ApiResult<Response> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    authorize_sql(&state, &ctx, req.connection_id, &req.sql, None)?;
    let prod_confirm = req
        .production_confirmation
        .or_else(|| extract_production_confirmation(&headers));
    let scoped_exec_id = req.execution_id.as_deref().map(|id| ctx.execution_key(id));
    let _exec_guard =
        state.track_execution(scoped_exec_id.as_deref(), req.connection_id, &ctx.actor);

    let multi = state
        .services
        .engine
        .sql
        .execute_multi(
            &SqlExecuteRequest {
                connection_id: req.connection_id,
                sql: req.sql,
                schema_name: req.schema_name,
                max_rows: req.max_rows.or(req.page_size),
                timeout_secs: req.timeout_secs,
                execution_id: scoped_exec_id,
                params: req.params,
                production_confirmation: prod_confirm,
                unscoped_mutation_confirmed: req.unscoped_mutation_confirmed,
                actor: Some(ctx.actor),
            },
            false,
        )
        .await?;

    Ok(Json(HttpMultiSqlResult(&multi)).into_response())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HttpSqlScriptRequest {
    connection_id: i64,
    #[serde(alias = "script")]
    sql: String,
    schema_name: Option<String>,
    delimiter: Option<String>,
    transaction_mode: Option<ScriptTransactionMode>,
    end_of_file_action: Option<ScriptEofAction>,
    max_rows: Option<usize>,
    timeout_secs: Option<u64>,
    execution_id: Option<String>,
    production_confirmation: Option<String>,
    #[serde(default)]
    unscoped_mutation_confirmed: bool,
}

async fn post_sql_execute_script(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(req): Json<HttpSqlScriptRequest>,
) -> ApiResult<Response> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    authorize_sql(
        &state,
        &ctx,
        req.connection_id,
        &req.sql,
        req.delimiter.as_deref(),
    )?;
    let prod_confirm = req
        .production_confirmation
        .or_else(|| extract_production_confirmation(&headers));
    let scoped_exec_id = req.execution_id.as_deref().map(|id| ctx.execution_key(id));
    let _exec_guard =
        state.track_execution(scoped_exec_id.as_deref(), req.connection_id, &ctx.actor);

    let res = state
        .services
        .engine
        .sql
        .execute_script(&SqlScriptRequest {
            connection_id: req.connection_id,
            script: req.sql,
            schema_name: req
                .schema_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned),
            delimiter: req.delimiter,
            transaction_mode: req.transaction_mode.unwrap_or_default(),
            end_of_file_action: req.end_of_file_action.unwrap_or_default(),
            max_rows: req.max_rows,
            timeout_secs: req.timeout_secs,
            execution_id: scoped_exec_id,
            production_confirmation: prod_confirm,
            unscoped_mutation_confirmed: req.unscoped_mutation_confirmed,
            actor: Some(ctx.actor),
        })
        .await?;

    Ok(Json(HttpScriptResponse {
        status: &res.status,
        elapsed_ms: res.elapsed_ms,
        executed_count: res.executed_count,
        results: HttpStatementResultList(&res.results),
        metadata_changed: res.metadata_changed,
        transaction_message: &res.transaction_outcome,
        notices: [],
    })
    .into_response())
}

async fn post_sql_explain(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(req): Json<HttpSqlRequest>,
) -> ApiResult<Response> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_permissions(&state.services.store, req.connection_id, &[Perm::Query])?;
    let prod_confirm = req
        .production_confirmation
        .or_else(|| extract_production_confirmation(&headers));
    let scoped_exec_id = req.execution_id.as_deref().map(|id| ctx.execution_key(id));
    let _exec_guard =
        state.track_execution(scoped_exec_id.as_deref(), req.connection_id, &ctx.actor);

    let resp = state
        .services
        .engine
        .sql
        .explain(&SqlExecuteRequest {
            connection_id: req.connection_id,
            sql: req.sql,
            schema_name: req.schema_name,
            max_rows: req.max_rows,
            timeout_secs: req.timeout_secs,
            execution_id: scoped_exec_id,
            params: req.params,
            production_confirmation: prod_confirm,
            unscoped_mutation_confirmed: false,
            actor: Some(ctx.actor),
        })
        .await?;

    Ok(Json(HttpExplainResult(&resp)).into_response())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FormatSqlRequest {
    sql: String,
    db_type: Option<DbType>,
    #[serde(default)]
    options: Option<zql_core::SqlFormatOptions>,
}

async fn post_sql_format(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(req): Json<FormatSqlRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_authenticated()?;
    let options = req.options.unwrap_or_default();
    let formatted = SqlFormatter::format_with_options(
        &req.sql,
        req.db_type.unwrap_or(DbType::PostgreSql),
        &options,
    );
    Ok(Json(json!({ "sql": formatted })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CancelExecutionBody {
    execution_id: String,
}

async fn cancel_sql_execution(
    state: &ServerState,
    ctx: &AuthContext,
    execution_id: &str,
) -> Result<bool, ZqlError> {
    ctx.require_authenticated()?;
    let trimmed = execution_id.trim();
    if trimmed.is_empty() {
        return Err(ZqlError::bad_request(ApiMsg::ExecutionIdEmpty.text()));
    }
    let scoped_id = ctx.execution_key(trimmed);

    if ctx.auth_type != "DISABLED" {
        let tracked = state
            .execution_connections
            .read()
            .ok()
            .and_then(|g| g.get(&scoped_id).cloned());
        match tracked {
            Some(entry) => {
                ctx.check_any_connection_permission(&state.services.store, entry.connection_id)?;
            }
            None => {
                let is_unrestricted_admin = !ctx.is_pat()
                    && ctx
                        .user
                        .as_ref()
                        .is_some_and(|u| u.role.eq_ignore_ascii_case("ADMIN"));
                if !is_unrestricted_admin {
                    return Err(ZqlError::forbidden(
                        ErrorCode::ConnectionAccessDenied,
                        ApiMsg::CancelSqlExecutionDenied.text(),
                    ));
                }
            }
        }
    }

    Ok(state.services.engine.executions.cancel(&scoped_id).await)
}

async fn post_sql_cancel_body(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(body): Json<CancelExecutionBody>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    let ok = cancel_sql_execution(&state, &ctx, &body.execution_id).await?;
    Ok(Json(json!({ "ok": ok })))
}

async fn post_sql_cancel_path(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    let ok = cancel_sql_execution(&state, &ctx, &id).await?;
    Ok(Json(json!({ "ok": ok })))
}

// ---------------------------------------------------------------------------
// Manual Transaction Handlers
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TxBeginRequest {
    connection_id: i64,
    schema_name: Option<String>,
    production_confirmation: Option<String>,
}

async fn post_tx_begin(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(req): Json<TxBeginRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_permissions(&state.services.store, req.connection_id, &[Perm::DataWrite])?;
    let prod_confirm = req
        .production_confirmation
        .or_else(|| extract_production_confirmation(&headers));
    let info = state
        .services
        .engine
        .sql
        .begin_transaction(
            req.connection_id,
            req.schema_name,
            &ctx.actor,
            prod_confirm.as_deref(),
        )
        .await?;
    if let Ok(mut guard) = state.tx_connections.write() {
        guard.insert(info.id.clone(), info.connection_id);
    }
    Ok(Json(
        serde_json::to_value(info).unwrap_or_else(|_| json!({})),
    ))
}

async fn enforce_tx_connection_scope(
    state: &ServerState,
    ctx: &AuthContext,
    tx_id: &str,
) -> Result<i64, ZqlError> {
    ctx.require_authenticated()?;
    let mapped = state
        .tx_connections
        .read()
        .ok()
        .and_then(|g| g.get(tx_id).copied());
    let conn_id = if let Some(cid) = mapped {
        Some(cid)
    } else {
        // Fallback scan if tx was opened outside this HTTP endpoint
        let mut found = None;
        if let Ok(conns) = state.services.engine.list_connections() {
            for c in conns {
                if let Some(active) = state
                    .services
                    .engine
                    .sql
                    .active_transaction(c.id, &ctx.actor)
                    .await
                    && active.id == tx_id
                {
                    found = Some(active.connection_id);
                    break;
                }
            }
        }
        found
    };
    let cid =
        conn_id.ok_or_else(|| ZqlError::bad_request(ApiMsg::TransactionNotFoundOrEnded.text()))?;
    ctx.require_permissions(&state.services.store, cid, &[Perm::DataWrite])?;
    Ok(cid)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TxActiveQuery {
    connection_id: i64,
}

async fn get_tx_active(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(q): Query<TxActiveQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_permissions(&state.services.store, q.connection_id, &[Perm::Query])?;
    let tx = state
        .services
        .engine
        .sql
        .active_transaction(q.connection_id, &ctx.actor)
        .await;
    Ok(Json(json!({ "transaction": tx })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TxExecRequest {
    sql: String,
    max_rows: Option<usize>,
    execution_id: Option<String>,
    #[serde(default, alias = "parameters", deserialize_with = "decode_parameters")]
    params: Option<HashMap<String, CellValue>>,
    #[serde(default)]
    unscoped_mutation_confirmed: bool,
}

async fn post_tx_execute(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<TxExecRequest>,
) -> ApiResult<Response> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    let cid = enforce_tx_connection_scope(&state, &ctx, &id).await?;
    authorize_sql(&state, &ctx, cid, &req.sql, None)?;
    let scoped_exec_id = req.execution_id.as_deref().map(|eid| ctx.execution_key(eid));
    let _exec_guard = state.track_execution(scoped_exec_id.as_deref(), cid, &ctx.actor);
    let mut resp = match state
        .services
        .engine
        .sql
        .execute_in_transaction_with_params(
            &id,
            &req.sql,
            req.params.as_ref(),
            &ctx.actor,
            req.unscoped_mutation_confirmed,
            scoped_exec_id.as_deref(),
            req.max_rows,
        )
        .await
    {
        Ok(r) => r,
        Err(err) => {
            if err.code == ErrorCode::TransactionNotFound
                && let Ok(mut guard) = state.tx_connections.write()
            {
                guard.remove(&id);
            }
            return Err(err.into());
        }
    };
    if let Some(limit) = req.max_rows.filter(|&n| n > 0) {
        for stmt in &mut resp.results {
            if let Some(ref mut r) = stmt.result
                && r.rows.len() > limit
            {
                r.rows.truncate(limit);
                r.row_locators.truncate(limit);
                r.has_more = true;
            }
        }
    }
    Ok(Json(HttpTxExecuteResponse {
        status: &resp.status,
        elapsed_ms: resp.elapsed_ms,
        executed_count: resp.executed_count,
        results: HttpStatementResultList(&resp.results),
        metadata_changed: resp.metadata_changed,
        transaction_message: None,
        notices: [],
        transaction: &resp.transaction,
    })
    .into_response())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TxPageRequest {
    sql: String,
    schema_name: Option<String>,
    max_rows: Option<usize>,
    page_size: Option<usize>,
    page: Option<usize>,
    offset: Option<usize>,
    query: Option<TableQuery>,
    sort_column: Option<String>,
    sort_direction: Option<String>,
    filters: Option<Vec<ResultFilter>>,
    execution_id: Option<String>,
    #[serde(default, alias = "parameters", deserialize_with = "decode_parameters")]
    params: Option<HashMap<String, CellValue>>,
    production_confirmation: Option<String>,
}

async fn post_tx_query_page(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(mut req): Json<TxPageRequest>,
) -> ApiResult<Response> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    let cid = enforce_tx_connection_scope(&state, &ctx, &id).await?;
    ctx.require_permissions(&state.services.store, cid, &[Perm::Query])?;
    authorize_sql(&state, &ctx, cid, &req.sql, None)?;

    let query = normalize_sql_page_query(
        req.query.take(),
        req.sort_column.take(),
        req.sort_direction.as_deref(),
        req.filters.take(),
    )?;
    let page_size = req
        .page_size
        .or(req.max_rows)
        .unwrap_or(200)
        .clamp(1, zql_engine::sql::HARD_SQL_MAX_ROWS);
    let offset = req
        .offset
        .unwrap_or_else(|| req.page.unwrap_or(0).saturating_mul(page_size));
    let prod_confirm = req
        .production_confirmation
        .or_else(|| extract_production_confirmation(&headers));
    let scoped_exec_id = req.execution_id.as_deref().map(|eid| ctx.execution_key(eid));
    let _exec_guard = state.track_execution(scoped_exec_id.as_deref(), cid, &ctx.actor);

    let result = match state
        .services
        .engine
        .sql
        .query_page_in_transaction(
            &id,
            &SqlPageRequest {
                connection_id: cid,
                sql: req.sql,
                schema_name: req.schema_name,
                offset,
                page_size,
                query,
                params: req.params,
                execution_id: scoped_exec_id,
                production_confirmation: prod_confirm,
                actor: Some(ctx.actor.clone()),
            },
            &ctx.actor,
        )
        .await
    {
        Ok(r) => r,
        Err(err) => {
            if err.code == ErrorCode::TransactionNotFound
                && let Ok(mut guard) = state.tx_connections.write()
            {
                guard.remove(&id);
            }
            return Err(err.into());
        }
    };

    Ok(Json(HttpSqlResult(&result)).into_response())
}

async fn post_tx_commit(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    enforce_tx_connection_scope(&state, &ctx, &id).await?;
    let info = match state
        .services
        .engine
        .sql
        .finish_transaction(&id, true, &ctx.actor)
        .await
    {
        Ok(info) => info,
        Err(err) => {
            if err.code == ErrorCode::TransactionNotFound
                && let Ok(mut guard) = state.tx_connections.write()
            {
                guard.remove(&id);
            }
            return Err(err.into());
        }
    };
    if let Ok(mut guard) = state.tx_connections.write() {
        guard.remove(&id);
    }
    Ok(Json(
        serde_json::to_value(info).unwrap_or_else(|_| json!({})),
    ))
}

async fn post_tx_rollback(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    enforce_tx_connection_scope(&state, &ctx, &id).await?;
    let info = match state
        .services
        .engine
        .sql
        .finish_transaction(&id, false, &ctx.actor)
        .await
    {
        Ok(info) => info,
        Err(err) => {
            if err.code == ErrorCode::TransactionNotFound
                && let Ok(mut guard) = state.tx_connections.write()
            {
                guard.remove(&id);
            }
            return Err(err.into());
        }
    };
    if let Ok(mut guard) = state.tx_connections.write() {
        guard.remove(&id);
    }
    Ok(Json(
        serde_json::to_value(info).unwrap_or_else(|_| json!({})),
    ))
}

// ---------------------------------------------------------------------------
// Background SQL Script Task Handlers
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScriptSubmitBody {
    connection_id: i64,
    #[serde(alias = "script")]
    sql: String,
    #[serde(default)]
    schema_name: Option<String>,
    delimiter: Option<String>,
    transaction_mode: Option<String>,
    end_of_file_action: Option<String>,
    on_error: Option<String>,
    production_confirmation: Option<String>,
    #[serde(default)]
    unscoped_mutation_confirmed: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ScriptTaskResponse {
    id: i64,
    status: String,
    phase: Option<String>,
    statement_total: Option<i64>,
    statement_current: i64,
    success_count: i64,
    failed_count: i64,
    unexecuted_count: i64,
    message: Option<String>,
}

impl ScriptTaskResponse {
    fn from_record(
        r: &SqlFileExecutionRecord,
        command_job: Option<&zql_store::SqlCommandJobRecord>,
    ) -> Self {
        let failed = if let Some(cmd) = command_job {
            cmd.failed_count.max(0)
        } else if r.status.eq_ignore_ascii_case("PARTIAL_SUCCESS") {
            (r.statement_total - r.statement_done).max(1)
        } else if r.status.eq_ignore_ascii_case("FAILED") {
            if r.failed_sql.is_some() || r.failed_start_line.is_some() {
                1
            } else {
                0
            }
        } else {
            0
        };
        let success = r.statement_done.max(0);
        let attempted = success.saturating_add(failed);
        let unexecuted = (r.statement_total - attempted).max(0);
        Self {
            id: r.id,
            status: r.status.clone(),
            phase: r.phase.clone(),
            statement_total: Some(r.statement_total),
            statement_current: attempted,
            success_count: success,
            failed_count: failed,
            unexecuted_count: unexecuted,
            message: r.message.clone(),
        }
    }
}

impl From<&SqlFileExecutionRecord> for ScriptTaskResponse {
    fn from(r: &SqlFileExecutionRecord) -> Self {
        Self::from_record(r, None)
    }
}

pub(crate) struct BackgroundScriptSpec {
    pub connection_id: i64,
    pub sql: String,
    pub schema_name: Option<String>,
    pub delimiter: Option<String>,
    pub tx_mode: ScriptTransactionMode,
    pub eof_action: ScriptEofAction,
    pub on_error: String,
    pub prod_confirm: Option<String>,
    pub unscoped_confirmed: bool,
    pub actor: String,
    pub owner_agent_id: Option<String>,
}

pub(crate) async fn spawn_background_script(
    state: &ServerState,
    spec: BackgroundScriptSpec,
) -> Result<SqlFileExecutionRecord, ZqlError> {
    run_script(state, spec, None).await
}

async fn run_script(
    state: &ServerState,
    spec: BackgroundScriptSpec,
    uploaded: Option<SqlFileExecutionRecord>,
) -> Result<SqlFileExecutionRecord, ZqlError> {
    let BackgroundScriptSpec {
        connection_id,
        sql,
        schema_name,
        delimiter,
        tx_mode,
        eof_action,
        on_error,
        prod_confirm,
        unscoped_confirmed,
        actor,
        owner_agent_id,
    } = spec;
    let schema_name = schema_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let profile = state.services.store.get_connection(connection_id)?;
    let spans = SqlSplitter::split(&sql, profile.db_type, delimiter.as_deref());
    if spans.is_empty() {
        return Err(ZqlError::bad_request(ApiMsg::SqlScriptEmpty.text()));
    }

    let mut worst = StatementKind::Query;
    let mut unscoped = Vec::new();
    for sp in &spans {
        if tx_mode == ScriptTransactionMode::Script {
            zql_engine::validate_managed_statement(&sp.sql, profile.db_type)?;
        }
        let c = SqlClassifier::classify(&sp.sql, profile.db_type);
        match c.kind {
            StatementKind::Ddl => {
                worst = StatementKind::Ddl;
            }
            StatementKind::Mutation => {
                if worst != StatementKind::Ddl {
                    worst = StatementKind::Mutation;
                }
            }
            StatementKind::Unknown => {
                if worst == StatementKind::Query {
                    worst = StatementKind::Unknown;
                }
            }
            StatementKind::Query => {
                if !c.readonly_safe && worst == StatementKind::Query {
                    worst = StatementKind::Unknown;
                }
            }
        }
        if c.is_unscoped_mutation {
            unscoped.push(sp.sql.clone());
        }
    }
    ExecutionGuard::check_execution(
        &profile,
        worst,
        prod_confirm.as_deref(),
        &unscoped,
        unscoped_confirmed,
    )?;

    // Register guarded coordinator slot BEFORE inserting DB record so queue-full never orphans a RUNNING row
    let op_id = format!("script:{}", Uuid::new_v4());
    let op_guard = state
        .services
        .ops
        .coordinator
        .register_guarded(
            &op_id,
            OperationKind::SqlFile,
            Some(profile.id),
            format_sql_script_op_title(&profile.name),
            spans.len() as u64,
        )
        .await?;
    let cancel = op_guard.cancel_token();

    let created_temp_file = uploaded.is_none();
    let file_path = match &uploaded {
        Some(rec) => std::path::PathBuf::from(&rec.file_path),
        None => persist_script(state, &sql).await?,
    };
    let now = Utc::now().to_rfc3339();
    let initial = SqlFileExecutionRecord {
        id: 0,
        connection_id: profile.id,
        connection_name: profile.name.clone(),
        target_db_type: profile.db_type.code().into(),
        file_name: "script.sql".into(),
        file_path: file_path.display().to_string(),
        file_size: sql.len() as i64,
        checksum_sha256: format!("{:x}", Sha256::digest(sql.as_bytes())),
        detected_charset: "UTF-8".into(),
        statement_delimiter: delimiter.clone(),
        transaction_mode: format!("{tx_mode:?}").to_ascii_uppercase(),
        end_of_file_action: format!("{eof_action:?}").to_ascii_uppercase(),
        transaction_control_count: 0,
        opaque_count: 0,
        commit_count: 0,
        rollback_count: 0,
        last_commit_index: None,
        transaction_outcome: None,
        status: "RUNNING".into(),
        phase: Some("EXECUTING".into()),
        processed_bytes: 0,
        statement_total: spans.len() as i64,
        statement_done: 0,
        failed_start_line: None,
        failed_end_line: None,
        failed_sql: None,
        compilation_errors: None,
        message: None,
        cancel_requested: false,
        actor: actor.clone(),
        owner_agent_id,
        started_at: Some(now.clone()),
        finished_at: None,
        created_at: now,
    };
    let store = &state.services.store;
    let mut rec = if let Some(uploaded) = uploaded {
        let rec = SqlFileExecutionRecord {
            id: uploaded.id,
            file_name: uploaded.file_name,
            created_at: uploaded.created_at,
            ..initial
        };
        store.claim_sql_file_execution(&rec)?;
        rec
    } else {
        match store.create_sql_file_execution(&initial) {
            Ok(rec) => rec,
            Err(err) => {
                let _ = tokio::fs::remove_file(&file_path).await;
                return Err(err);
            }
        }
    };
    if let Err(err) = store.create_sql_command_job(rec.id, &on_error) {
        if created_temp_file {
            let _ = tokio::fs::remove_file(&file_path).await;
        }
        rec.status = "FAILED".into();
        rec.phase = Some("FAILED".into());
        rec.finished_at = Some(Utc::now().to_rfc3339());
        rec.message = Some(err.message.clone());
        let _ = store.update_sql_file_execution(&rec);
        return Err(err);
    }
    if let Ok(mut guard) = state.script_op_ids.write() {
        guard.insert(rec.id, op_id.clone());
    }

    let services = state.services.clone();
    let script_op_ids = state.script_op_ids.clone();
    let mut bg_rec = rec.clone();
    let continue_on_error = on_error.eq_ignore_ascii_case("CONTINUE");
    let use_tx = tx_mode == ScriptTransactionMode::Script;

    let req_locale = current_locale();
    tokio::spawn(with_locale_async(req_locale, async move {
        // Move RAII `OperationGuard` into task so slot is ALWAYS released even on panic
        let op_guard = op_guard;
        let dialect = services
            .engine
            .dialects
            .dialect_for(profile.db_type, &profile.jdbc_url);
        let mut compile_errors_by_object: std::collections::BTreeMap<
            (String, String, String),
            Vec<zql_core::CompilationError>,
        > = std::collections::BTreeMap::new();
        let exec_res: Result<(), ZqlError> = async {
            let (session, _tunnel) = services.engine.pools.open_dedicated(profile.id).await?;
            services.engine.pools.ensure_current(&profile)?;
            if let Some(ns) = schema_name.as_deref() {
                if cancel.is_cancelled() {
                    bg_rec.cancel_requested = true;
                    bg_rec.status = "CANCELLED".into();
                    bg_rec.phase = Some("CANCELLED".into());
                    bg_rec.message = Some(ApiMsg::ScriptCancelled.text().into());
                    bg_rec.finished_at = Some(Utc::now().to_rfc3339());
                    let _ = services.store.update_sql_file_execution(&bg_rec);
                    return Ok(());
                }
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => {
                        bg_rec.cancel_requested = true;
                        bg_rec.status = "CANCELLED".into();
                        bg_rec.phase = Some("CANCELLED".into());
                        bg_rec.message = Some(ApiMsg::ScriptCancelled.text().into());
                        bg_rec.finished_at = Some(Utc::now().to_rfc3339());
                        let _ = services.store.update_sql_file_execution(&bg_rec);
                        return Ok(());
                    }
                    res = session.activate_namespace(ns) => res?,
                }
            }
            if use_tx {
                session.begin_transaction().await?;
            }
            let mut done = 0i64;
            let mut failed_any = false;
            for (index, span) in spans.iter().enumerate() {
                let started = std::time::Instant::now();
                if cancel.is_cancelled() {
                    bg_rec.cancel_requested = true;
                    break;
                }
                let c = SqlClassifier::classify(&span.sql, profile.db_type);
                let is_tx_ctrl = c.detailed_kind == DetailedStatementKind::TransactionControl;
                if is_tx_ctrl {
                    bg_rec.transaction_control_count += 1;
                }
                if c.detailed_kind == DetailedStatementKind::Other {
                    bg_rec.opaque_count += 1;
                }
                let res = if statement_returns_rows(&span.sql, profile.db_type) {
                    session
                        .execute_query(&span.sql, &[], 500, 300, cancel.clone())
                        .await
                        .map(|_| ())
                } else {
                    session
                        .execute_update(&span.sql, &[], 300, cancel.clone())
                        .await
                        .map(|_| ())
                };
                let (kind, text) = match &res {
                    Ok(()) => ("SUCCESS", ApiMsg::ExecutionSucceeded.text()),
                    Err(e) => ("ERROR", e.message.as_str()),
                };
                let _ = services.store.append_sql_command_log(
                    bg_rec.id,
                    kind,
                    Some(index as i64 + 1),
                    Some(span.start_line as i64),
                    Some(span.end_line as i64),
                    Some(started.elapsed().as_millis() as i64),
                    text,
                );
                bg_rec.processed_bytes = span.end_offset as i64;
                if cancel.is_cancelled() {
                    bg_rec.cancel_requested = true;
                    break;
                }
                match res {
                    Ok(()) => {
                        done += 1;
                        bg_rec.statement_done = done;
                        if is_tx_ctrl && !use_tx {
                            let lead = leading_sql_keyword(&span.sql);
                            if lead == "COMMIT" {
                                bg_rec.commit_count += 1;
                                bg_rec.last_commit_index = Some(done);
                            } else if lead == "ROLLBACK" && !is_rollback_to_savepoint(&span.sql) {
                                bg_rec.rollback_count += 1;
                            }
                        }
                        if let Some(err_sql) = dialect.compilation_errors_sql()
                            && c.kind == StatementKind::Ddl
                            && let Some((key, errs)) = collect_oracle_compilation_errors(
                                &session,
                                err_sql,
                                &span.sql,
                                profile.db_type,
                            )
                            .await
                        {
                            apply_compilation_errors_snapshot(
                                &mut compile_errors_by_object,
                                key,
                                errs,
                            );
                        }
                        let _ = services.store.update_sql_file_execution(&bg_rec);
                        op_guard
                            .update_progress(
                                Some("EXECUTING"),
                                done as u64,
                                Some(spans.len() as u64),
                            )
                            .await;
                    }
                    Err(e) => {
                        failed_any = true;
                        bg_rec.failed_start_line = Some(span.start_line as i64);
                        bg_rec.failed_end_line = Some(span.end_line as i64);
                        bg_rec.failed_sql = Some(span.sql.clone());
                        bg_rec.message = Some(e.message);
                        // 某些错误会让数据库自动结束事务，后续语句可能变成自动提交。
                        if use_tx || !continue_on_error {
                            if use_tx {
                                zql_ops::sql_file::rollback_script(session.as_ref(), &mut bg_rec)
                                    .await?;
                            }
                            let collected: Vec<zql_core::CompilationError> =
                                compile_errors_by_object
                                    .values()
                                    .flatten()
                                    .cloned()
                                    .collect();
                            bg_rec.compilation_errors = if collected.is_empty() {
                                None
                            } else {
                                serde_json::to_string(&collected).ok()
                            };
                            bg_rec.status = "FAILED".into();
                            bg_rec.phase = Some("FAILED".into());
                            bg_rec.finished_at = Some(Utc::now().to_rfc3339());
                            let _ = services.store.update_sql_file_execution(&bg_rec);
                            return Ok(());
                        }
                    }
                }
            }
            let collected: Vec<zql_core::CompilationError> = compile_errors_by_object
                .values()
                .flatten()
                .cloned()
                .collect();
            bg_rec.compilation_errors = if collected.is_empty() {
                None
            } else {
                serde_json::to_string(&collected).ok()
            };
            if bg_rec.cancel_requested || cancel.is_cancelled() {
                bg_rec.cancel_requested = true;
                if use_tx {
                    zql_ops::sql_file::rollback_script(session.as_ref(), &mut bg_rec).await?;
                }
                bg_rec.status = "CANCELLED".into();
                bg_rec.phase = Some("CANCELLED".into());
                bg_rec.message = Some(ApiMsg::ScriptCancelled.text().into());
            } else {
                let mut commit_unknown = false;
                let mut cancelled_before_commit = false;
                if use_tx {
                    if eof_action == ScriptEofAction::Commit && !failed_any {
                        let entered_committing = services
                            .store
                            .mark_sql_file_execution_committing(bg_rec.id)
                            .unwrap_or(false);
                        if !entered_committing || cancel.is_cancelled() {
                            cancelled_before_commit = true;
                            bg_rec.cancel_requested = true;
                            zql_ops::sql_file::rollback_script(session.as_ref(), &mut bg_rec)
                                .await?;
                        } else {
                            bg_rec.phase = Some("COMMITTING".into());
                            op_guard
                                .update_progress(
                                    Some("COMMITTING"),
                                    done as u64,
                                    Some(spans.len() as u64),
                                )
                                .await;
                            match session.commit_transaction().await {
                                Ok(()) => {
                                    bg_rec.commit_count += 1;
                                    bg_rec.last_commit_index = Some(done);
                                    bg_rec.transaction_outcome = Some("COMMITTED".into());
                                    bg_rec.cancel_requested =
                                        bg_rec.cancel_requested || cancel.is_cancelled();
                                }
                                Err(err) => {
                                    commit_unknown = true;
                                    bg_rec.transaction_outcome = Some("COMMIT_UNKNOWN".into());
                                    bg_rec.message = Some(err.message);
                                    bg_rec.cancel_requested =
                                        bg_rec.cancel_requested || cancel.is_cancelled();
                                }
                            }
                        }
                    } else {
                        zql_ops::sql_file::rollback_script(session.as_ref(), &mut bg_rec).await?;
                    }
                }
                if cancelled_before_commit {
                    bg_rec.status = "CANCELLED".into();
                    bg_rec.phase = Some("CANCELLED".into());
                    bg_rec.message = Some(ApiMsg::ScriptCancelled.text().into());
                } else if commit_unknown {
                    bg_rec.status = "UNKNOWN".into();
                    bg_rec.phase = Some("UNKNOWN".into());
                } else {
                    bg_rec.status = if failed_any {
                        "PARTIAL_SUCCESS".into()
                    } else {
                        "SUCCESS".into()
                    };
                    bg_rec.phase = Some("DONE".into());
                }
            }
            bg_rec.finished_at = Some(Utc::now().to_rfc3339());
            let _ = services.store.update_sql_file_execution(&bg_rec);
            Ok(())
        }
        .await;

        if let Err(err) = exec_res {
            let collected: Vec<zql_core::CompilationError> = compile_errors_by_object
                .values()
                .flatten()
                .cloned()
                .collect();
            if !collected.is_empty() {
                bg_rec.compilation_errors = serde_json::to_string(&collected).ok();
            }
            bg_rec.status = "FAILED".into();
            bg_rec.phase = Some("FAILED".into());
            bg_rec.message = Some(err.message);
            bg_rec.finished_at = Some(Utc::now().to_rfc3339());
            let _ = services.store.update_sql_file_execution(&bg_rec);
        }
        services
            .engine
            .metadata
            .invalidate_connection(profile.id)
            .await;
        if let Ok(mut guard) = script_op_ids.write() {
            guard.remove(&bg_rec.id);
        }
        op_guard.finish();
    }));

    Ok(rec)
}

pub(crate) fn apply_compilation_errors_snapshot(
    map: &mut std::collections::BTreeMap<(String, String, String), Vec<zql_core::CompilationError>>,
    key: (String, String, String),
    errors: Vec<zql_core::CompilationError>,
) {
    if errors.is_empty() {
        map.remove(&key);
    } else {
        map.insert(key, errors);
    }
}

/// Detect Oracle/OB-Oracle/DM `CREATE`/`ALTER` programmable object or view DDL and query
/// `ALL_ERRORS` for compilation diagnostics, keyed by `(owner, name, type)` so a clean
/// recompile later in the same script clears stale errors (R-21).
pub(crate) async fn collect_oracle_compilation_errors(
    session: &std::sync::Arc<dyn zql_engine::DbSession>,
    err_sql: &str,
    sql: &str,
    db_type: DbType,
) -> Option<((String, String, String), Vec<zql_core::CompilationError>)> {
    let (schema, obj_name, obj_type) = extract_oracle_ddl_object(sql, db_type)?;
    let owner_upper = schema
        .as_deref()
        .map(str::to_ascii_uppercase)
        .unwrap_or_default();
    let name_upper = obj_name.to_ascii_uppercase();
    let type_upper = obj_type.to_ascii_uppercase();
    let key = (owner_upper, name_upper.clone(), type_upper.clone());
    let params = [
        schema
            .map(|s| CellValue::from(s.to_ascii_uppercase()))
            .unwrap_or(CellValue::Null),
        CellValue::from(name_upper),
        CellValue::from(type_upper),
    ];
    let res = session
        .execute_query(
            err_sql,
            &params,
            200,
            10,
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .ok()?;
    let errs = res
        .rows
        .into_iter()
        .filter_map(|r| {
            let line = match r.first()? {
                CellValue::Int(n) => *n as i32,
                CellValue::String(s) => s.parse().ok()?,
                _ => 0,
            };
            let position = match r.get(1) {
                Some(CellValue::Int(n)) => *n as i32,
                Some(CellValue::String(s)) => s.parse().unwrap_or(0),
                _ => 0,
            };
            let text = r.get(2)?.as_display_string();
            Some(zql_core::CompilationError {
                line,
                position,
                text,
            })
        })
        .collect();
    Some((key, errs))
}

pub(super) fn leading_sql_keyword(sql: &str) -> String {
    strip_leading_sql_comments_and_ws(sql)
        .split(|c: char| c.is_whitespace() || c == '(' || c == ';')
        .next()
        .unwrap_or("")
        .to_ascii_uppercase()
}

pub(super) fn is_rollback_to_savepoint(sql: &str) -> bool {
    let tokens: Vec<String> = strip_leading_sql_comments_and_ws(sql)
        .split_whitespace()
        .take(4)
        .map(|s| s.to_ascii_uppercase())
        .collect();
    tokens.len() >= 3 && tokens[0] == "ROLLBACK" && (tokens[1] == "TO" || tokens[2] == "TO")
}

/// Returns `true` when executing `sql` on `db_type` may return rows (mirrors `zql_ops::statement_returns_rows`,
/// including SQLite `PRAGMA` statements that return result sets under `rusqlite`).
pub(super) fn statement_returns_rows(sql: &str, db_type: DbType) -> bool {
    let classified = SqlClassifier::classify(sql, db_type);
    if classified.detailed_kind == DetailedStatementKind::Query
        || classified.kind == StatementKind::Query
    {
        return true;
    }
    if db_type == DbType::Sqlite && leading_sql_keyword(sql) == "PRAGMA" {
        return true;
    }
    false
}

fn strip_leading_sql_comments_and_ws(mut s: &str) -> &str {
    loop {
        s = s.trim_start();
        if let Some(rest) = s.strip_prefix("--") {
            s = rest.split_once('\n').map_or("", |(_, tail)| tail);
        } else if let Some(rest) = s.strip_prefix("/*") {
            s = rest.split_once("*/").map_or("", |(_, tail)| tail);
        } else {
            return s;
        }
    }
}

fn extract_oracle_ddl_object(
    sql: &str,
    db_type: DbType,
) -> Option<(Option<String>, String, String)> {
    let classified = SqlClassifier::classify(sql, db_type);
    if let Some(rh) = classified.routine_header {
        return Some((rh.schema_name, rh.object_name, rh.object_type));
    }
    let cleaned = strip_leading_sql_comments_and_ws(sql);
    let tokens: Vec<&str> = cleaned
        .split(|c: char| c.is_whitespace() || c == '(')
        .filter(|s| !s.is_empty())
        .take(10)
        .collect();
    if tokens.len() < 3 {
        return None;
    }
    if tokens[0].eq_ignore_ascii_case("CREATE") {
        let mut idx = 1;
        if tokens
            .get(idx)
            .is_some_and(|t| t.eq_ignore_ascii_case("OR"))
            && tokens
                .get(idx + 1)
                .is_some_and(|t| t.eq_ignore_ascii_case("REPLACE"))
        {
            idx += 2;
        }
        if tokens
            .get(idx)
            .is_some_and(|t| t.eq_ignore_ascii_case("FORCE") || t.eq_ignore_ascii_case("NOFORCE"))
        {
            idx += 1;
        }
        let kind = if tokens
            .get(idx)
            .is_some_and(|t| t.eq_ignore_ascii_case("MATERIALIZED"))
            && tokens
                .get(idx + 1)
                .is_some_and(|t| t.eq_ignore_ascii_case("VIEW"))
        {
            idx += 2;
            "MATERIALIZED VIEW"
        } else if tokens
            .get(idx)
            .is_some_and(|t| t.eq_ignore_ascii_case("VIEW"))
        {
            idx += 1;
            "VIEW"
        } else {
            return None;
        };
        let raw = tokens.get(idx)?;
        let unq = |s: &str| {
            s.trim_matches(|c| matches!(c, '"' | '`' | '[' | ']'))
                .to_string()
        };
        let (sch, name) = match raw.split_once('.') {
            Some((s, n)) => (Some(unq(s)), unq(n)),
            None => (None, unq(raw)),
        };
        return Some((sch, name, kind.into()));
    }
    None
}

async fn post_script_submit(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(req): Json<ScriptSubmitBody>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    authorize_sql(
        &state,
        &ctx,
        req.connection_id,
        &req.sql,
        req.delimiter.as_deref(),
    )?;
    let prod_confirm = req
        .production_confirmation
        .or_else(|| extract_production_confirmation(&headers));

    let tx_mode = match req
        .transaction_mode
        .as_deref()
        .map(str::to_ascii_uppercase)
        .as_deref()
    {
        Some("SCRIPT") => ScriptTransactionMode::Script,
        _ => ScriptTransactionMode::Autocommit,
    };
    let eof_action = match req
        .end_of_file_action
        .as_deref()
        .map(str::to_ascii_uppercase)
        .as_deref()
    {
        Some("COMMIT") => ScriptEofAction::Commit,
        _ => ScriptEofAction::Rollback,
    };
    if tx_mode == ScriptTransactionMode::Script {
        ctx.require_permissions(&state.services.store, req.connection_id, &[Perm::DataWrite])?;
    }
    let on_error = req.on_error.unwrap_or_else(|| "STOP".into());

    let effective_schema = req
        .schema_name
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(ToOwned::to_owned);

    let rec = spawn_background_script(
        &state,
        BackgroundScriptSpec {
            connection_id: req.connection_id,
            sql: req.sql,
            schema_name: effective_schema.clone(),
            delimiter: req.delimiter,
            tx_mode,
            eof_action,
            on_error,
            prod_confirm,
            unscoped_confirmed: req.unscoped_mutation_confirmed,
            actor: ctx.actor,
            owner_agent_id: None,
        },
    )
    .await?;

    let mut view = file_view_with_store(&state.services.store, &rec);
    if let Some(obj) = view.as_object_mut() {
        obj.insert("schemaName".into(), json!(effective_schema));
    }
    Ok((StatusCode::ACCEPTED, Json(view)))
}

async fn get_script_status(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    let mut rec = state.services.store.get_sql_file_execution(id)?;
    check_file(&state, &ctx, &rec)?;
    // While `start_file` has accepted the job (202) and the spawned `execute_existing` task is
    // running off-thread preflight prior to `claim_sql_file_execution`, never regress status back
    // to `READY` for polling callers; likewise keep RUNNING while command-log sync finalizes.
    if rec.status == "READY"
        && state
            .claiming_sql_files
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&id)
    {
        rec.status = "RUNNING".into();
        rec.phase = Some("PREPARING".into());
    } else if state
        .finalizing_sql_files
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(&id)
    {
        rec.status = "RUNNING".into();
        rec.phase = Some("EXECUTING".into());
    }
    Ok(Json(file_view_with_store(&state.services.store, &rec)))
}

async fn post_script_cancel(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_authenticated()?;
    let rec = state.services.store.get_sql_file_execution(id)?;
    check_file(&state, &ctx, &rec)?;
    state.services.store.request_sql_file_cancel(id)?;
    let mapped_op = state
        .script_op_ids
        .read()
        .ok()
        .and_then(|g| g.get(&id).cloned());
    if let Some(op_id) = mapped_op {
        let _ = state.services.ops.coordinator.cancel(&op_id).await;
    }
    let _ = state
        .services
        .ops
        .coordinator
        .cancel(&format!("script:{id}"))
        .await;
    let _ = state
        .services
        .ops
        .coordinator
        .cancel(&format!("sqlfile:{id}"))
        .await;
    let _ = state
        .services
        .ops
        .coordinator
        .cancel(&format!("cmd:{id}"))
        .await;
    let latest = state.services.store.get_sql_file_execution(id)?;
    Ok(Json(file_view_with_store(&state.services.store, &latest)))
}

// ---------------------------------------------------------------------------
// Metadata Handlers
// ---------------------------------------------------------------------------

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct MetadataListQuery {
    #[serde(alias = "schemaName")]
    schema: Option<String>,
    keyword: Option<String>,
    #[serde(alias = "type")]
    object_type: Option<String>,
    page: Option<usize>,
    page_size: Option<usize>,
}

async fn get_metadata_overview(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(conn_id): Path<i64>,
    Query(q): Query<MetadataListQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_permissions(&state.services.store, conn_id, &[Perm::ViewMetadata])?;
    let profile = state.services.engine.get_connection(conn_id)?;
    let namespaces = state
        .services
        .engine
        .metadata
        .list_namespaces(conn_id)
        .await?;
    let page = q.page.unwrap_or(0);
    let page_size = q.page_size.unwrap_or(200);
    let object_type = q
        .object_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let obj_page = state
        .services
        .engine
        .metadata
        .list_objects_page(
            conn_id,
            q.schema.as_deref(),
            q.keyword.as_deref(),
            object_type,
            page,
            page_size,
        )
        .await?;

    let objects: Vec<Value> = obj_page
        .items
        .iter()
        .map(|o| {
            json!({
                "schemaName": o.schema_name,
                "name": o.name,
                "type": o.object_type,
                "remarks": o.remarks,
            })
        })
        .collect();

    Ok(Json(json!({
        "dbType": profile.db_type,
        "currentSchema": obj_page.schema_name.or(profile.default_schema),
        "namespaces": namespaces,
        "schemas": namespaces,
        "objects": objects,
        "totalObjects": obj_page.total,
        "page": obj_page.page,
        "pageSize": obj_page.page_size,
        "hasMore": obj_page.has_more,
    })))
}

async fn get_metadata_namespaces(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(conn_id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_permissions(&state.services.store, conn_id, &[Perm::ViewMetadata])?;
    let profile = state.services.engine.get_connection(conn_id)?;
    let namespaces = state
        .services
        .engine
        .metadata
        .list_namespaces(conn_id)
        .await?;
    Ok(Json(json!({
        "currentSchema": profile.default_schema,
        "namespaces": namespaces,
    })))
}

async fn get_metadata_objects(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(conn_id): Path<i64>,
    Query(q): Query<MetadataListQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_permissions(&state.services.store, conn_id, &[Perm::ViewMetadata])?;
    let object_type = q
        .object_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let obj_page = state
        .services
        .engine
        .metadata
        .list_objects_page(
            conn_id,
            q.schema.as_deref(),
            q.keyword.as_deref(),
            object_type,
            q.page.unwrap_or(0),
            q.page_size.unwrap_or(200),
        )
        .await?;
    Ok(Json(
        serde_json::to_value(obj_page).unwrap_or_else(|_| json!({})),
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ObjectTargetQuery {
    object_name: String,
    schema_name: Option<String>,
}

async fn get_metadata_detail(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(conn_id): Path<i64>,
    Query(q): Query<ObjectTargetQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_permissions(&state.services.store, conn_id, &[Perm::ViewMetadata])?;
    let detail = state
        .services
        .engine
        .metadata
        .object_detail(conn_id, q.schema_name.as_deref(), &q.object_name)
        .await?;
    let mut value = json!(detail);
    value["type"] = json!(detail.object_type);
    value["importedKeys"] = json!(detail.foreign_keys);
    value["exportedKeys"] = json!(detail.incoming_foreign_keys);
    Ok(Json(value))
}

async fn get_metadata_structure(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(conn_id): Path<i64>,
    Query(q): Query<ObjectTargetQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_permissions(&state.services.store, conn_id, &[Perm::ViewMetadata])?;
    let detail = state
        .services
        .engine
        .metadata
        .object_detail(conn_id, q.schema_name.as_deref(), &q.object_name)
        .await?;
    Ok(Json(json!({
        "schemaName": detail.schema_name,
        "name": detail.name,
        "objectType": detail.object_type,
        "type": detail.object_type,
        "remarks": detail.remarks,
        "primaryKeys": detail.primary_keys,
        "indexes": detail.indexes,
        "structureVersion": detail.structure_version,
    })))
}

async fn get_metadata_columns(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(conn_id): Path<i64>,
    Query(q): Query<ObjectTargetQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_permissions(&state.services.store, conn_id, &[Perm::ViewMetadata])?;
    let detail = state
        .services
        .engine
        .metadata
        .object_detail(conn_id, q.schema_name.as_deref(), &q.object_name)
        .await?;
    Ok(Json(json!({
        "schemaName": detail.schema_name,
        "name": detail.name,
        "columns": detail.columns,
        "primaryKeys": detail.primary_keys,
        "structureVersion": detail.structure_version,
    })))
}

async fn get_metadata_relations(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(conn_id): Path<i64>,
    Query(q): Query<ObjectTargetQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_permissions(&state.services.store, conn_id, &[Perm::ViewMetadata])?;
    let detail = state
        .services
        .engine
        .metadata
        .object_detail(conn_id, q.schema_name.as_deref(), &q.object_name)
        .await?;
    let incoming = if detail.incoming_foreign_keys.is_empty() {
        state
            .services
            .engine
            .metadata
            .incoming_foreign_keys(conn_id, q.schema_name.as_deref(), &q.object_name)
            .await?
    } else {
        detail.incoming_foreign_keys
    };
    Ok(Json(json!({
        "schemaName": detail.schema_name,
        "name": detail.name,
        "foreignKeys": detail.foreign_keys,
        "incomingForeignKeys": incoming,
        "importedKeys": detail.foreign_keys,
        "exportedKeys": incoming,
        "structureVersion": detail.structure_version,
    })))
}

async fn get_metadata_ddl(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(conn_id): Path<i64>,
    Query(q): Query<ObjectTargetQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_permissions(&state.services.store, conn_id, &[Perm::ViewMetadata])?;
    let ddl = state
        .services
        .engine
        .metadata
        .object_ddl(conn_id, q.schema_name.as_deref(), &q.object_name)
        .await?;
    Ok(Json(json!({ "ddl": ddl, "source": "engine" })))
}

#[derive(Deserialize)]
struct SearchQuery {
    keyword: String,
    schema: Option<String>,
    limit: Option<usize>,
}

async fn get_metadata_search(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(conn_id): Path<i64>,
    Query(q): Query<SearchQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_permissions(&state.services.store, conn_id, &[Perm::ViewMetadata])?;
    let res = state
        .services
        .engine
        .metadata
        .search_objects_with_truncation(
            conn_id,
            q.schema.as_deref(),
            &q.keyword,
            q.limit.unwrap_or(50),
        )
        .await?;
    let total = res.items.len();
    Ok(Json(json!({
        "hits": res.items,
        "items": res.items,
        "total": total,
        "totalMatched": res.total_matched,
        "truncated": res.truncated,
    })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MetadataSchemaQuery {
    schema_name: Option<String>,
    #[serde(default)]
    refresh: bool,
}

async fn get_metadata_completion_catalog(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(conn_id): Path<i64>,
    Query(q): Query<MetadataSchemaQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_permissions(&state.services.store, conn_id, &[Perm::ViewMetadata])?;
    if q.refresh {
        state
            .services
            .engine
            .metadata
            .invalidate_schema(conn_id, q.schema_name.as_deref())
            .await;
    }
    let catalog = state
        .services
        .engine
        .metadata
        .completion_catalog(conn_id, q.schema_name.as_deref())
        .await?;
    Ok(Json(
        serde_json::to_value(catalog).unwrap_or_else(|_| json!({})),
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MetadataRowCountQuery {
    schema_name: Option<String>,
    #[serde(alias = "objectName")]
    table_name: String,
    timeout_secs: Option<u64>,
}

async fn get_metadata_row_count(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(conn_id): Path<i64>,
    Query(q): Query<MetadataRowCountQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_permissions(&state.services.store, conn_id, &[Perm::Query])?;
    let started = std::time::Instant::now();
    let count = state
        .services
        .engine
        .metadata
        .object_row_count(
            conn_id,
            q.schema_name.as_deref(),
            &q.table_name,
            q.timeout_secs.unwrap_or(30).min(300),
        )
        .await?;
    Ok(Json(
        json!({ "rowCount": count, "tableName": q.table_name, "value":count, "exact":true, "elapsedMs":started.elapsed().as_millis() }),
    ))
}

async fn get_metadata_table_properties(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(conn_id): Path<i64>,
    Query(q): Query<ObjectTargetQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_permissions(&state.services.store, conn_id, &[Perm::ViewMetadata])?;
    let properties = state
        .services
        .engine
        .metadata
        .inspect_mysql_table_properties(conn_id, q.schema_name.as_deref(), &q.object_name)
        .await?;
    let mut result = json!(properties);
    result["version"] = json!(schema::version(&result));
    result["characterSet"] = result["charset"].clone();
    Ok(Json(result))
}

async fn get_metadata_oracle_storage(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(conn_id): Path<i64>,
    Query(q): Query<ObjectTargetQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_permissions(&state.services.store, conn_id, &[Perm::ViewMetadata])?;
    let storage = state
        .services
        .engine
        .metadata
        .inspect_oracle_table_storage(conn_id, q.schema_name.as_deref(), &q.object_name)
        .await?;
    Ok(Json(
        serde_json::to_value(storage).unwrap_or_else(|_| json!({})),
    ))
}

// ---------------------------------------------------------------------------
// Export Handlers (All 6 Formats)
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HttpSqlExportRequest {
    connection_id: i64,
    sql: String,
    format: String,
    schema_name: Option<String>,
    target_table: Option<String>,
    #[serde(default, alias = "parameters", deserialize_with = "decode_parameters")]
    params: Option<HashMap<String, CellValue>>,
    #[serde(default)]
    full_result: bool,
    target_table_parts: Option<Vec<String>>,
    #[serde(default)]
    csv_bom: bool,
    max_rows: Option<usize>,
    execution_id: Option<String>,
    production_confirmation: Option<String>,
}

async fn post_sql_export(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(req): Json<HttpSqlExportRequest>,
) -> ApiResult<Response> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_permissions(
        &state.services.store,
        req.connection_id,
        &[Perm::Query, Perm::Export],
    )?;
    let format = parse_export_format(&req.format)?;
    let target_table = req.target_table.or_else(|| {
        req.target_table_parts
            .filter(|p| !p.is_empty())
            .map(|p| p.join("."))
    });
    let prod_confirm = req
        .production_confirmation
        .or_else(|| extract_production_confirmation(&headers));
    let scoped_exec_id = req
        .execution_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|id| ctx.execution_key(id));
    let _exec_guard =
        state.track_execution(scoped_exec_id.as_deref(), req.connection_id, &ctx.actor);
    let cancel_guard = scoped_exec_id
        .as_deref()
        .map(|eid| state.services.engine.executions.register_guard(eid));
    let cancel_token = cancel_guard
        .as_ref()
        .map(|g| g.cancel_token())
        .unwrap_or_default();

    let artifact = state
        .services
        .engine
        .data_edit
        .export_bound_query(
            &QueryExportRequest {
                connection_id: req.connection_id,
                schema_name: req.schema_name.clone(),
                sql: req.sql.clone(),
                format,
                target_table,
                csv_bom: req.csv_bom,
                max_rows: if req.full_result {
                    Some(100_000)
                } else {
                    req.max_rows
                },
                production_confirmation: prod_confirm,
                actor: Some(ctx.actor),
            },
            req.params.as_ref(),
            cancel_token,
        )
        .await?;

    Ok(build_export_response(artifact))
}

async fn post_table_data(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(mut request): Json<TableDataRequest>,
) -> ApiResult<Json<zql_core::TablePage>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_permissions(&state.services.store, request.connection_id, &[Perm::Query])?;
    request.actor = Some(ctx.actor);
    let page = state
        .services
        .engine
        .data_edit
        .browse_table(&request)
        .await?;
    Ok(Json(page))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TableCountQuery {
    connection_id: i64,
    schema_name: Option<String>,
    table_name: String,
    timeout_secs: Option<u64>,
}

async fn get_table_row_count(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(query): Query<TableCountQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_permissions(&state.services.store, query.connection_id, &[Perm::Query])?;
    let count = state
        .services
        .engine
        .data_edit
        .count_rows(
            query.connection_id,
            query.schema_name.as_deref(),
            &query.table_name,
            query.timeout_secs.unwrap_or(30).min(300),
        )
        .await?;
    Ok(Json(
        json!({ "rowCount": count, "tableName": query.table_name }),
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HttpTableExportQuery {
    connection_id: i64,
    schema_name: Option<String>,
    table_name: String,
    #[serde(default)]
    filters: Vec<zql_core::TableFilterRule>,
    #[serde(default)]
    sorts: Vec<zql_core::TableSortRule>,
    #[serde(default)]
    filter_logic: zql_core::FilterLogic,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HttpTableExportRequest {
    query: HttpTableExportQuery,
    format: String,
    #[serde(default)]
    csv_bom: bool,
    max_rows: Option<usize>,
    production_confirmation: Option<String>,
}

async fn post_table_export(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(req): Json<HttpTableExportRequest>,
) -> ApiResult<Response> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_permissions(
        &state.services.store,
        req.query.connection_id,
        &[Perm::Query, Perm::Export],
    )?;
    let format = parse_export_format(&req.format)?;
    let prod_confirm = req
        .production_confirmation
        .or_else(|| extract_production_confirmation(&headers));
    let table_query = TableQuery {
        filters: req.query.filters,
        sorts: req.query.sorts,
        filter_logic: req.query.filter_logic,
    };

    let artifact = state
        .services
        .engine
        .data_edit
        .export_table(&TableExportRequest {
            connection_id: req.query.connection_id,
            schema_name: req.query.schema_name.clone(),
            table_name: req.query.table_name.clone(),
            format,
            query: table_query,
            csv_bom: req.csv_bom,
            max_rows: req.max_rows,
            production_confirmation: prod_confirm,
            actor: Some(ctx.actor),
        })
        .await?;

    Ok(build_export_response(artifact))
}

pub(crate) fn parse_export_format(raw: &str) -> Result<ExportFormat, ZqlError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "csv" => Ok(ExportFormat::Csv),
        "json" => Ok(ExportFormat::Json),
        "sql" => Ok(ExportFormat::Sql),
        "xml" => Ok(ExportFormat::Xml),
        "markdown" | "md" => Ok(ExportFormat::Markdown),
        "xlsx" => Ok(ExportFormat::Xlsx),
        other => Err(ZqlError::bad_request(format_unsupported_export_format(
            other,
        ))),
    }
}

fn build_export_response(artifact: zql_engine::ExportArtifact) -> Response {
    let mut resp = (StatusCode::OK, artifact.bytes).into_response();
    if let Ok(ct) = HeaderValue::from_str(&artifact.content_type) {
        resp.headers_mut().insert(header::CONTENT_TYPE, ct);
    }
    if let Ok(cd) = HeaderValue::from_str(&format!(
        "attachment; filename=\"{}\"",
        artifact.file_name.replace('"', "_")
    )) {
        resp.headers_mut().insert(header::CONTENT_DISPOSITION, cd);
    }
    resp.headers_mut()
        .insert("x-export-row-count", artifact.row_count.into());
    if let Some(limit) = artifact.row_limit {
        resp.headers_mut()
            .insert("x-export-row-limit", limit.into());
    }
    resp.headers_mut().insert(
        "x-export-truncated",
        HeaderValue::from_static(if artifact.truncated { "true" } else { "false" }),
    );
    resp
}

// ---------------------------------------------------------------------------
// Active Background Operations + SSE Stream
// ---------------------------------------------------------------------------

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct ActiveOpsQuery {
    connection_id: Option<i64>,
}

fn visible_operations(
    state: &ServerState,
    ctx: &crate::auth::AuthContext,
    mut snap: zql_ops::ActiveOperationsSnapshot,
    filter: Option<i64>,
) -> zql_ops::ActiveOperationsSnapshot {
    snap.items.retain(|item| match item.connection_id {
        Some(id) => {
            filter.is_none_or(|f| id == f)
                && ctx.has_permissions(&state.services.store, id, &[Perm::BackupRestore])
        }
        None => filter.is_none() && ctx.is_admin(),
    });
    zql_ops::ActiveOperationsSnapshot::from_items(snap.items)
}

async fn get_active_operations(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(q): Query<ActiveOpsQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    if let Some(cid) = q.connection_id {
        ctx.require_permissions(&state.services.store, cid, &[Perm::BackupRestore])?;
    }
    let snap = state
        .services
        .ops
        .coordinator
        .snapshot(q.connection_id)
        .await;
    let snap = visible_operations(&state, &ctx, snap, q.connection_id);
    Ok(Json(
        serde_json::to_value(snap).unwrap_or_else(|_| json!({})),
    ))
}

struct SseLoopState {
    rx: tokio::sync::broadcast::Receiver<BackendEvent>,
    state: ServerState,
    ctx: AuthContext,
    locale: Locale,
    last_payload: String,
    deadline: tokio::time::Instant,
    shutdown: tokio_util::sync::CancellationToken,
    terminated: bool,
    _permit: tokio::sync::OwnedSemaphorePermit,
}

async fn stream_active_operations(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(q): Query<ActiveOpsQuery>,
    axum::extract::OriginalUri(uri): axum::extract::OriginalUri,
) -> ApiResult<Sse<impl Stream<Item = Result<Event, Infallible>>>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    let scope = match uri.path() {
        "/api/scheduled-queries/stream" => StreamScope::ScheduledExports,
        "/api/operations/stream" => StreamScope::AllOperations,
        _ => StreamScope::RestoreOperations,
    };
    if let Some(cid) = q.connection_id {
        match scope {
            StreamScope::ScheduledExports => {
                ctx.require_permissions(&state.services.store, cid, &[Perm::Query, Perm::Export])?;
            }
            StreamScope::RestoreOperations => {
                ctx.require_permissions(&state.services.store, cid, &[Perm::BackupRestore])?;
            }
            StreamScope::AllOperations => {
                ctx.check_any_connection_permission(&state.services.store, cid)?;
            }
        }
    }

    let permit = state.sse_permits.clone().try_acquire_owned().map_err(|_| {
        ZqlError::new(
            429,
            ErrorCode::AccessDenied,
            ApiMsg::SseTooManyConnections.text(),
        )
    })?;

    let rx = state.services.subscribe_events();
    let initial = state
        .services
        .ops
        .coordinator
        .snapshot(q.connection_id)
        .await;
    let filter_conn = q.connection_id;

    let initial = stream_payload(&state, &ctx, initial, filter_conn, scope);
    let initial_data = serde_json::to_string(&initial).unwrap_or_else(|_| "{}".into());
    let first_data = initial_data.clone();
    let first = futures::stream::once(async move {
        Ok::<Event, Infallible>(Event::default().event("operations").data(first_data))
    });

    let deadline = tokio::time::Instant::now() + state.sse_max_duration;
    let shutdown = state.shutdown_token.clone();
    let loop_state = SseLoopState {
        rx,
        state,
        ctx,
        locale: current_locale(),
        last_payload: initial_data,
        deadline,
        shutdown,
        terminated: false,
        _permit: permit,
    };

    let rest = futures::stream::unfold(loop_state, move |mut st| async move {
        if st.terminated {
            return None;
        }
        loop {
            tokio::select! {
                _ = st.shutdown.cancelled() => {
                    return None;
                }
                _ = tokio::time::sleep_until(st.deadline) => {
                    st.terminated = true;
                    let timeout_ev = Event::default()
                        .event("timeout")
                        .data(json!({
                            "reason": "stream_timeout",
                            "reconnect": true,
                            "message": ApiMsg::SseMaxLifetimeReached.get(st.locale)
                        }).to_string());
                    return Some((Ok::<Event, Infallible>(timeout_ev), st));
                }
                recv = st.rx.recv() => {
                    match recv {
                        Ok(BackendEvent::OperationsChanged(snap)) => {
                            let filtered = stream_payload(&st.state, &st.ctx, snap, filter_conn, scope);
                            let data = serde_json::to_string(&filtered).unwrap_or_else(|_| "{}".into());
                            if data == st.last_payload {
                                continue;
                            }
                            st.last_payload = data.clone();
                            let ev = Event::default().event("operations").data(data);
                            return Some((Ok::<Event, Infallible>(ev), st));
                        }
                        Ok(_) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            // Immediately resync latest snapshot to avoid dropping terminal transitions
                            let fresh = st.state.services.ops.coordinator.snapshot(filter_conn).await;
                            let filtered = stream_payload(&st.state, &st.ctx, fresh, filter_conn, scope);
                            let data = serde_json::to_string(&filtered).unwrap_or_else(|_| "{}".into());
                            if data == st.last_payload {
                                continue;
                            }
                            st.last_payload = data.clone();
                            let ev = Event::default().event("operations").data(data);
                            return Some((Ok::<Event, Infallible>(ev), st));
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
                    }
                }
            }
        }
    });

    let stream = futures::StreamExt::chain(first, rest);

    Ok(Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("keep-alive"),
    ))
}

#[cfg(test)]
mod perf_serializer_tests {
    use super::*;
    use zql_core::{CompilationError, ResultColumn, SqlResult};

    #[test]
    fn http_sql_result_matches_legacy_value_serialization_exact_fields() {
        for edit_pk_columns in [vec![], vec![("id".to_string(), 0usize)]] {
            let res = SqlResult {
                columns: vec![ResultColumn {
                    key: "id".into(),
                    label: "id".into(),
                    type_name: Some("INTEGER".into()),
                    nullable: false,
                    source_table: Some("users".into()),
                    source_column: Some("id".into()),
                    editable: true,
                    remarks: Some("pk".into()),
                }],
                rows: zql_core::CellRows::from(vec![
                    vec![CellValue::Int(1)],
                    vec![CellValue::Null],
                    vec![CellValue::from("")],
                ]),
                row_locators: vec![Some("loc1".into()), None, None],
                edit_pk_columns,
                affected_rows: 3,
                elapsed_ms: 12,
                has_more: true,
                offset: 10,
                page_size: 50,
                pageable: true,
                editable: true,
                edit_schema: Some("public".into()),
                edit_table: Some("users".into()),
                warnings: vec!["w1".into()],
                compilation_errors: vec![CompilationError {
                    line: 1,
                    position: 2,
                    text: "err".into(),
                }],
                binary_cells: Some(vec![0b1]),
            };

            let mut legacy = serde_json::to_value(&res).unwrap();
            legacy
                .as_object_mut()
                .unwrap()
                .insert("resultSet".into(), json!(!res.columns.is_empty()));
            legacy
                .as_object_mut()
                .unwrap()
                .insert("truncated".into(), json!(res.has_more));

            let zero_copy = serde_json::to_value(HttpSqlResult(&res)).unwrap();
            assert_eq!(zero_copy, legacy);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r21_oracle_compilation_error_extractor_and_snapshot_overwrite() {
        let extracted = extract_oracle_ddl_object(
            "-- leading comment\nCREATE OR REPLACE PROCEDURE hr.calc_bonus AS BEGIN NULL; END;",
            DbType::Oracle,
        );
        assert_eq!(
            extracted,
            Some((
                Some("hr".to_string()),
                "calc_bonus".to_string(),
                "PROCEDURE".to_string()
            ))
        );

        let view = extract_oracle_ddl_object(
            "/* block */ CREATE OR REPLACE FORCE VIEW hr.v_emp AS SELECT 1 FROM dual",
            DbType::Dameng,
        );
        assert_eq!(
            view,
            Some((
                Some("hr".to_string()),
                "v_emp".to_string(),
                "VIEW".to_string()
            ))
        );

        let mut map = std::collections::BTreeMap::new();
        let key = (
            "HR".to_string(),
            "CALC_BONUS".to_string(),
            "PROCEDURE".to_string(),
        );
        apply_compilation_errors_snapshot(
            &mut map,
            key.clone(),
            vec![zql_core::CompilationError {
                line: 2,
                position: 5,
                text: "PLS-00103".to_string(),
            }],
        );
        assert_eq!(map.len(), 1);
        // Clean recompile of same object removes stale errors
        apply_compilation_errors_snapshot(&mut map, key, Vec::new());
        assert!(map.is_empty());
    }

    #[test]
    fn statement_returns_rows_and_savepoint_rollback_helpers_match_ops() {
        assert!(statement_returns_rows("SELECT 1", DbType::Sqlite));
        assert!(statement_returns_rows(
            "-- comment\nPRAGMA journal_mode = WAL",
            DbType::Sqlite
        ));
        assert!(statement_returns_rows(
            "/* block */ pragma user_version",
            DbType::Sqlite
        ));
        assert!(!statement_returns_rows(
            "CREATE TABLE t(id INT)",
            DbType::Sqlite
        ));
        assert!(is_rollback_to_savepoint("ROLLBACK TO SAVEPOINT sp1"));
        assert!(is_rollback_to_savepoint(
            "-- c\nROLLBACK TRANSACTION TO sp1"
        ));
        assert!(!is_rollback_to_savepoint("ROLLBACK"));
        assert!(!is_rollback_to_savepoint("ROLLBACK WORK"));
    }
}
