use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use chrono::Utc;
use futures::stream::Stream;
use zql_core::{
    CellValue, ConnectionRequest, DbType, ErrorCode, ExecutionGuard, ExportFormat, ZqlError,
    ScriptEofAction, ScriptTransactionMode, StatementKind, TableQuery,
};
use zql_dialects::{DetailedStatementKind, SqlClassifier, SqlFormatter, SqlSplitter};
use zql_engine::{
    DataChangeBatch, QueryExportRequest, SqlExecuteRequest, SqlPageRequest, SqlScriptRequest,
    TableDataRequest, TableExportRequest, TestConnectionRequest,
};
use zql_ops::{
    BackendEvent, BackupStorageRegistry, OperationKind, RestoreStartRequest,
    DirectMigrationRequest, ExportArtifactRequest, ImportArtifactRequest, MigrationAssessRequest,
    SchemaDiffRequest, ScheduledQueryCreateRequest, VerificationLevel,
};
use zql_store::{AuditLogQuery, BackupTaskRequest, SqlFileExecutionRecord, StorageProfileRequest};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::convert::Infallible;
use std::time::Duration;
use uuid::Uuid;

use crate::auth::{
    ApiError, ApiResult, AuthMode, SESSION_COOKIE_NAME, ServerState,
    extract_production_confirmation, resolve_auth_context,
};
use crate::lifecycle::SERVER_VERSION;

pub const API_VERSION: u32 = 1;

pub fn api_router() -> Router<ServerState> {
    Router::new()
        // System & Auth
        .route("/api/system/info", get(get_system_info))
        .route("/api/auth/status", get(get_auth_status))
        .route("/api/auth/whoami", get(get_whoami))
        .route("/api/auth/me", get(get_whoami))
        .route("/api/auth/login", post(post_login))
        .route("/api/auth/logout", post(post_logout))
        // Admin & Token Management (PAT-blocked)
        .route("/api/tokens", get(list_my_tokens).post(create_my_token))
        .route("/api/auth/tokens", get(list_my_tokens).post(create_my_token))
        .route("/api/tokens/{id}", delete(revoke_my_token))
        .route("/api/auth/tokens/{id}", delete(revoke_my_token))
        .route("/api/admin/users", get(list_admin_users))
        .route("/api/admin/mcp/settings", get(get_admin_mcp_settings))
        .route("/api/audit", get(get_audit_logs))
        .route("/api/audit/verify", get(get_audit_verification))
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
        .route("/api/storage-profiles/{id}/test", post(test_storage_profile))
        .route("/api/restores/uploads", post(post_restore_upload))
        .route("/api/restores/preflight", post(post_restore_preflight))
        .route("/api/restores", get(get_restore_jobs).post(post_restore_start))
        .route("/api/restores/{id}", get(get_restore_job))
        .route(
            "/api/migrations",
            get(get_migration_jobs).post(post_migration_direct),
        )
        .route("/api/migrations/supported-dialects", get(get_migration_dialects))
        .route("/api/migrations/assess", post(post_migration_assess))
        .route("/api/migrations/export", post(post_migration_export))
        .route("/api/migrations/import", post(post_migration_import))
        .route("/api/migrations/artifacts", get(get_migration_artifacts))
        .route("/api/migrations/artifacts/{id}", get(get_migration_artifact))
        .route("/api/migrations/{id}", get(get_migration_job))
        .route("/api/migrations/{id}/items", get(get_migration_items))
        .route("/api/migrations/{id}/retry", post(post_migration_retry))
        .route("/api/migrations/{id}/verify", post(post_migration_verify))
        .route("/api/migrations/{id}/report", get(get_migration_report))
        // Operations compatibility endpoints
        .route("/api/native-tools", get(get_native_tools))
        .route(
            "/api/backups",
            get(get_backup_tasks).post(post_backup_task),
        )
        .route("/api/backups/preview-cron", post(post_backup_cron_preview))
        .route("/api/backups/{id}", delete(delete_backup_task))
        .route("/api/backups/{id}/run", post(post_backup_run))
        .route("/api/backups/{id}/history", get(get_backup_history))
        .route(
            "/api/scheduled-queries",
            get(get_scheduled_queries).post(post_scheduled_query),
        )
        .route("/api/scheduled-queries/{id}", delete(delete_scheduled_query))
        .route("/api/scheduled-queries/{id}/run", post(post_scheduled_query_run))
        .route("/api/scheduled-queries/{id}/runs", get(get_scheduled_query_runs))
        .route("/api/schema-diff", post(post_schema_diff))
        .route(
            "/api/schema-snapshots",
            get(get_schema_snapshots).post(post_schema_snapshot),
        )
        // Connections & Pools
        .route("/api/connections", get(list_connections).post(create_connection))
        .route("/api/connections/pools", get(get_pool_overview))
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
        .route("/api/sql/query", post(post_sql_query))
        .route("/api/sql/execute", post(post_sql_execute))
        .route("/api/sql/execute-parameterized", post(post_sql_execute))
        .route("/api/sql/execute-script", post(post_sql_execute_script))
        .route("/api/sql/explain", post(post_sql_explain))
        .route("/api/sql/format", post(post_sql_format))
        .route("/api/sql/cancel", post(post_sql_cancel_body))
        .route("/api/sql/executions/{id}/cancel", post(post_sql_cancel_path))
        // Manual Transactions (both `/api/sql/transactions/*` and `/api/sql/tx/*`)
        .route("/api/sql/transactions", post(post_tx_begin))
        .route("/api/sql/tx/begin", post(post_tx_begin))
        .route("/api/sql/transactions/active", get(get_tx_active))
        .route("/api/sql/tx/status", get(get_tx_active))
        .route("/api/sql/transactions/{id}/execute", post(post_tx_execute))
        .route("/api/sql/tx/{id}/execute", post(post_tx_execute))
        .route("/api/sql/transactions/{id}/commit", post(post_tx_commit))
        .route("/api/sql/tx/{id}/commit", post(post_tx_commit))
        .route("/api/sql/transactions/{id}/rollback", post(post_tx_rollback))
        .route("/api/sql/tx/{id}/rollback", post(post_tx_rollback))
        // Background SQL Scripts (CLI `/api/sql-file-executions/*`, `/api/sql/scripts/*`, `/api/sql/commands/*`)
        .route("/api/sql-file-executions/scripts", post(post_script_submit))
        .route("/api/sql-file-executions/commands", post(post_script_submit))
        .route("/api/sql/scripts", post(post_script_submit))
        .route("/api/sql/scripts/submit", post(post_script_submit))
        .route("/api/sql/commands/submit", post(post_script_submit))
        .route("/api/sql-file-executions/{id}", get(get_script_status))
        .route("/api/sql/scripts/{id}", get(get_script_status))
        .route("/api/sql/commands/{id}", get(get_script_status))
        .route("/api/sql-file-executions/{id}/cancel", post(post_script_cancel))
        .route("/api/sql/scripts/{id}/cancel", post(post_script_cancel))
        .route("/api/sql/commands/{id}/cancel", post(post_script_cancel))
        // Metadata
        .route("/api/metadata/{conn_id}", get(get_metadata_overview))
        .route("/api/metadata/{conn_id}/namespaces", get(get_metadata_namespaces))
        .route("/api/metadata/{conn_id}/objects", get(get_metadata_objects))
        .route("/api/metadata/{conn_id}/objects/page", get(get_metadata_objects))
        .route("/api/metadata/{conn_id}/objects/detail", get(get_metadata_detail))
        .route("/api/metadata/{conn_id}/describe", get(get_metadata_detail))
        .route("/api/metadata/{conn_id}/objects/ddl", get(get_metadata_ddl))
        .route("/api/metadata/{conn_id}/ddl", get(get_metadata_ddl))
        .route("/api/metadata/{conn_id}/search", get(get_metadata_search))
        .route(
            "/api/metadata/{conn_id}/completion-catalog",
            get(get_metadata_completion_catalog),
        )
        .route(
            "/api/metadata/{conn_id}/schema-diagram",
            get(get_metadata_schema_diagram),
        )
        .route(
            "/api/metadata/{conn_id}/row-count",
            get(get_metadata_row_count),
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
        .route("/api/export", post(post_sql_export))
        .route(
            "/api/data/table",
            get(get_table_data).post(post_table_data),
        )
        .route("/api/data/table/browse", post(post_table_data))
        .route("/api/data/count", get(get_table_row_count))
        .route("/api/data/preview", post(post_data_preview))
        .route("/api/data/commit", post(post_data_commit))
        .route("/api/data/conflict-row", post(post_data_conflict_row))
        .route("/api/data/table/export", post(post_table_export))
        .route("/api/data/export", post(post_table_export))
        // Active Background Operations + SSE stream
        .route("/api/restores/operations/active", get(get_active_operations))
        .route("/api/restores/operations/stream", get(stream_active_operations))
}

// ---------------------------------------------------------------------------
// System & Auth Handlers
// ---------------------------------------------------------------------------

async fn get_system_info(State(state): State<ServerState>) -> Json<Value> {
    Json(json!({
        "product": "ZQL",
        "version": SERVER_VERSION,
        "apiVersion": API_VERSION,
        "mode": state.mode.as_str(),
        "authMode": state.auth_mode.as_str(),
    }))
}

async fn get_auth_status(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    Ok(Json(json!({
        "mode": state.mode.as_str(),
        "authMode": state.auth_mode.as_str(),
        "authenticated": ctx.authenticated,
        "authType": ctx.auth_type,
        "username": ctx.user.as_ref().map(|u| u.username.as_str()),
        "role": ctx.user.as_ref().map(|u| u.role.as_str()),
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

async fn post_login(
    State(state): State<ServerState>,
    Json(req): Json<LoginRequest>,
) -> ApiResult<Response> {
    if state.auth_mode == AuthMode::Disabled {
        return Err(ApiError(ZqlError::new(
            400,
            ErrorCode::AuthDisabled,
            "当前服务端未启用用户认证。",
        )));
    }
    let user = state
        .services
        .store
        .authenticate_local_user(&req.username, &req.password)?;
    let session = state.sessions.create(&user);
    let cookie = format!(
        "{SESSION_COOKIE_NAME}={}; HttpOnly; SameSite=Lax; Path=/",
        session.session_id
    );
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

async fn post_logout(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    if let Some(sid) = ctx.session_id {
        state.sessions.remove(&sid);
    }
    let mut resp = Json(json!({ "ok": true })).into_response();
    if let Ok(hv) = HeaderValue::from_str(&format!(
        "{SESSION_COOKIE_NAME}=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0"
    )) {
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
    Ok(Json(serde_json::to_value(tokens).unwrap_or_else(|_| json!([]))))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateTokenBody {
    name: String,
    #[serde(default)]
    connection_ids: Vec<i64>,
    expires_at: Option<String>,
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
            "Desktop 免认证模式下无需创建个人访问令牌。",
        )
    })?;
    let scope = if body.connection_ids.is_empty() {
        "ALL"
    } else {
        "SELECTED"
    };
    let created = state.services.store.create_access_token(
        user.id,
        &body.name,
        scope,
        &body.connection_ids,
        body.expires_at.as_deref(),
    )?;
    Ok(Json(serde_json::to_value(created).unwrap_or_else(|_| json!({}))))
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
            ZqlError::new(401, ErrorCode::AuthRequired, "请先登录。")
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
                    "无权吊销其他用户的访问令牌。",
                )));
            }
        }
    }
    state.services.store.revoke_access_token(&id)?;
    Ok(Json(json!({ "ok": true })))
}

async fn list_admin_users(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_admin()?;
    let users = state.services.store.list_users()?;
    Ok(Json(serde_json::to_value(users).unwrap_or_else(|_| json!([]))))
}

async fn get_admin_mcp_settings(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_admin()?;
    let settings = state.services.store.get_mcp_settings()?;
    Ok(Json(serde_json::to_value(settings).unwrap_or_else(|_| json!({}))))
}

async fn get_audit_logs(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(query): Query<AuditLogQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    if let Some(connection_id) = query.connection_id {
        ctx.check_connection_scope(connection_id)?;
    }
    let entries = state.services.store.query_audit_logs(&query)?;
    let entries: Vec<_> = entries
        .into_iter()
        .filter(|entry| {
            entry
                .connection_id
                .map(|id| ctx.allows_connection(id))
                .unwrap_or(true)
        })
        .collect();
    Ok(Json(json!({
        "items": entries.clone(),
        "entries": entries,
        "total": entries.len(),
    })))
}

async fn get_audit_verification(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_admin()?;
    let verification = state.services.store.verify_audit_chain()?;
    Ok(Json(
        serde_json::to_value(verification).unwrap_or_else(|_| json!({})),
    ))
}

async fn get_audit_export(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(query): Query<AuditLogQuery>,
) -> ApiResult<Response> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    if let Some(connection_id) = query.connection_id {
        ctx.check_connection_scope(connection_id)?;
    }
    let csv = state.services.store.export_audit_logs_csv(&query)?;
    let mut response = csv.into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/csv; charset=utf-8"),
    );
    response.headers_mut().insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_static("attachment; filename=\"zql-audit.csv\""),
    );
    Ok(response)
}

async fn get_storage_profiles(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_admin()?;
    let profiles = state.services.store.list_storage_profiles()?;
    Ok(Json(serde_json::to_value(profiles).unwrap_or_else(|_| json!([]))))
}

async fn post_storage_profile(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(request): Json<StorageProfileRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_admin()?;
    let profile = state.services.store.create_storage_profile(&request)?;
    Ok((
        StatusCode::CREATED,
        Json(serde_json::to_value(profile).unwrap_or_else(|_| json!({}))),
    ))
}

async fn get_storage_profile(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_admin()?;
    let profile = state.services.store.get_storage_profile(id)?;
    Ok(Json(serde_json::to_value(profile).unwrap_or_else(|_| json!({}))))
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
    Ok(Json(serde_json::to_value(profile).unwrap_or_else(|_| json!({}))))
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

async fn post_restore_upload(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(request): Json<RestoreUploadRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_authenticated()?;
    if request.original_name.trim().is_empty() {
        return Err(ApiError::from(ZqlError::bad_request("恢复文件名不能为空。")));
    }
    let bytes = BASE64
        .decode(request.content_base64.trim())
        .map_err(|e| ZqlError::bad_request(format!("恢复文件 Base64 无效：{e}")))?;
    if bytes.is_empty() {
        return Err(ApiError::from(ZqlError::bad_request("恢复文件不能为空。")));
    }
    let upload = state.services.ops.restore.register_upload(
        request.original_name.trim(),
        &bytes,
        request.source_db_type.as_deref(),
        ctx.user.as_ref().map(|user| user.id),
    )?;
    Ok((
        StatusCode::CREATED,
        Json(serde_json::to_value(upload).unwrap_or_else(|_| json!({}))),
    ))
}

async fn post_restore_preflight(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(request): Json<RestorePreflightRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    ctx.check_connection_scope(request.target_connection_id)?;
    let upload = state.services.store.get_restore_upload(request.upload_id)?;
    let preflight = state.services.ops.restore.preflight(
        std::path::Path::new(&upload.file_path),
        request.target_connection_id,
        request
            .source_db_type
            .as_deref()
            .or(upload.source_db_type.as_deref()),
    )?;
    Ok(Json(serde_json::to_value(preflight).unwrap_or_else(|_| json!({}))))
}

async fn post_restore_start(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(mut request): Json<RestoreStartRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_authenticated()?;
    ctx.check_connection_scope(request.target_connection_id)?;
    request.production_confirmation = request
        .production_confirmation
        .or_else(|| extract_production_confirmation(&headers));
    request.actor = Some(ctx.actor);

    if request.source_kind.eq_ignore_ascii_case("UPLOAD") {
        let upload = state.services.store.get_restore_upload(request.source_id)?;
        request.source_name = upload.original_name;
        request.source_file_path = upload.file_path;
    } else {
        let allowed_root = state.services.store.home().backups_dir();
        let source = std::fs::canonicalize(&request.source_file_path)
            .map_err(|e| ZqlError::bad_request(format!("无法访问恢复文件：{e}")))?;
        let root = std::fs::canonicalize(allowed_root)
            .map_err(|e| ZqlError::bad_request(format!("无法解析备份目录：{e}")))?;
        if !source.starts_with(root) {
            return Err(ApiError::from(ZqlError::forbidden(
                ErrorCode::AccessDenied,
                "恢复文件必须位于 ZQL 备份目录内。",
            )));
        }
        request.source_file_path = source.display().to_string();
    }
    let job = state.services.ops.restore.execute_restore(&request).await?;
    Ok(Json(serde_json::to_value(job).unwrap_or_else(|_| json!({}))))
}

async fn get_restore_jobs(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(query): Query<LimitQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    let jobs = state.services.store.list_restore_jobs(query.limit.unwrap_or(100))?;
    let jobs: Vec<_> = jobs
        .into_iter()
        .filter(|job| ctx.allows_connection(job.target_connection_id))
        .collect();
    Ok(Json(serde_json::to_value(jobs).unwrap_or_else(|_| json!([]))))
}

async fn get_restore_job(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    let job = state.services.store.get_restore_job(id)?;
    ctx.check_connection_scope(job.target_connection_id)?;
    Ok(Json(serde_json::to_value(job).unwrap_or_else(|_| json!({}))))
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

async fn post_migration_assess(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(mut request): Json<MigrationAssessRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    if let Some(connection_id) = request.source_connection_id {
        ctx.check_connection_scope(connection_id)?;
    }
    if let Some(connection_id) = request.target_connection_id {
        ctx.check_connection_scope(connection_id)?;
    }
    if request.options.production_confirmation.is_none() {
        request.options.production_confirmation = extract_production_confirmation(&headers);
    }
    let assessment = state.services.ops.migration.assess(&request).await?;
    Ok(Json(serde_json::to_value(assessment).unwrap_or_else(|_| json!({}))))
}

async fn post_migration_direct(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(mut request): Json<DirectMigrationRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_authenticated()?;
    ctx.check_connection_scope(request.source_connection_id)?;
    ctx.check_connection_scope(request.target_connection_id)?;
    request.actor = ctx.actor;
    if request.options.production_confirmation.is_none() {
        request.options.production_confirmation = extract_production_confirmation(&headers);
    }
    let summary = state.services.ops.migration.start_direct_migration(request).await?;
    Ok(Json(serde_json::to_value(summary).unwrap_or_else(|_| json!({}))))
}

async fn post_migration_export(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(mut request): Json<ExportArtifactRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_authenticated()?;
    ctx.check_connection_scope(request.source_connection_id)?;
    request.actor = ctx.actor;
    let summary = state.services.ops.migration.export_to_artifact(request).await?;
    Ok(Json(serde_json::to_value(summary).unwrap_or_else(|_| json!({}))))
}

async fn post_migration_import(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(mut request): Json<ImportArtifactRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_authenticated()?;
    ctx.check_connection_scope(request.target_connection_id)?;
    request.actor = ctx.actor;
    let summary = state.services.ops.migration.import_from_artifact(request).await?;
    Ok(Json(serde_json::to_value(summary).unwrap_or_else(|_| json!({}))))
}

async fn get_migration_artifacts(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(query): Query<LimitQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    let artifacts = state
        .services
        .ops
        .migration
        .list_artifacts(query.limit.unwrap_or(100))?;
    Ok(Json(serde_json::to_value(artifacts).unwrap_or_else(|_| json!([]))))
}

async fn get_migration_artifact(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    let artifact = state.services.ops.migration.get_artifact(id)?;
    Ok(Json(serde_json::to_value(artifact).unwrap_or_else(|_| json!({}))))
}

async fn get_migration_jobs(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(query): Query<LimitQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    let jobs = state.services.ops.migration.list_jobs(query.limit.unwrap_or(100))?;
    let jobs: Vec<_> = jobs
        .into_iter()
        .filter(|job| {
            job.source_connection_id
                .or(job.target_connection_id)
                .map(|id| ctx.allows_connection(id))
                .unwrap_or(true)
        })
        .collect();
    Ok(Json(serde_json::to_value(jobs).unwrap_or_else(|_| json!([]))))
}

async fn get_migration_job(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    let job = state.services.ops.migration.get_job(id)?;
    if let Some(connection_id) = job.source_connection_id.or(job.target_connection_id) {
        ctx.check_connection_scope(connection_id)?;
    }
    Ok(Json(serde_json::to_value(job).unwrap_or_else(|_| json!({}))))
}

async fn get_migration_items(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    let job = state.services.ops.migration.get_job(id)?;
    if let Some(connection_id) = job.source_connection_id.or(job.target_connection_id) {
        ctx.check_connection_scope(connection_id)?;
    }
    let items = state.services.ops.migration.list_job_items(id)?;
    Ok(Json(serde_json::to_value(items).unwrap_or_else(|_| json!([]))))
}

async fn post_migration_retry(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_authenticated()?;
    let job = state.services.ops.migration.get_job(id)?;
    if let Some(connection_id) = job.target_connection_id {
        ctx.check_connection_scope(connection_id)?;
    }
    let summary = state.services.ops.migration.retry_failed(id, &ctx.actor).await?;
    Ok(Json(serde_json::to_value(summary).unwrap_or_else(|_| json!({}))))
}

async fn post_migration_verify(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(request): Json<MigrationVerifyRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    let job = state.services.ops.migration.get_job(id)?;
    if let Some(connection_id) = job.target_connection_id {
        ctx.check_connection_scope(connection_id)?;
    }
    let level = match request.level.trim().to_ascii_uppercase().as_str() {
        "NONE" => VerificationLevel::None,
        "L1" | "L1_COUNT" => VerificationLevel::L1Count,
        "L2" | "L2_SAMPLED" => VerificationLevel::L2Sampled,
        "L3" | "L3_FULL_HASH" | "L3FULLHASH" => VerificationLevel::L3FullHash,
        _ => return Err(ApiError::from(ZqlError::bad_request("无效的迁移校验级别。"))),
    };
    let report = state.services.ops.migration.verify_job(id, level).await?;
    Ok(Json(serde_json::to_value(report).unwrap_or_else(|_| json!({}))))
}

async fn get_migration_report(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Response> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    let job = state.services.ops.migration.get_job(id)?;
    if let Some(connection_id) = job.source_connection_id.or(job.target_connection_id) {
        ctx.check_connection_scope(connection_id)?;
    }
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
struct RestoreUploadRequest {
    original_name: String,
    content_base64: String,
    source_db_type: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RestorePreflightRequest {
    upload_id: i64,
    target_connection_id: i64,
    source_db_type: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MigrationVerifyRequest {
    level: String,
}

async fn get_native_tools(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    let response = state.services.ops.native_tools.detect_all().await;
    Ok(Json(serde_json::to_value(response).unwrap_or_else(|_| json!({}))))
}

async fn get_backup_tasks(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(query): Query<BackupTaskQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    if let Some(connection_id) = query.connection_id {
        ctx.check_connection_scope(connection_id)?;
    }
    let tasks = state.services.ops.backup.list_tasks(query.connection_id)?;
    let tasks: Vec<_> = tasks
        .into_iter()
        .filter(|task| ctx.allows_connection(task.connection_id))
        .collect();
    Ok(Json(serde_json::to_value(tasks).unwrap_or_else(|_| json!([]))))
}

async fn post_backup_task(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(mut request): Json<BackupTaskRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_authenticated()?;
    ctx.check_connection_scope(request.connection_id)?;
    request.name = request.name.trim().to_string();
    if request.name.is_empty() {
        return Err(ApiError::from(ZqlError::bad_request("备份任务名称不能为空。")));
    }
    let task = state.services.ops.backup.create_task(&request, &ctx.actor)?;
    Ok((
        StatusCode::CREATED,
        Json(serde_json::to_value(task).unwrap_or_else(|_| json!({}))),
    ))
}

async fn post_backup_cron_preview(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(request): Json<BackupCronPreviewRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    let response = state.services.ops.backup.preview_cron(
        &request.cron,
        request.schedule_zone.as_deref(),
        request.count.unwrap_or(5),
    )?;
    Ok(Json(serde_json::to_value(response).unwrap_or_else(|_| json!({}))))
}

async fn delete_backup_task(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_authenticated()?;
    let task = state.services.store.get_backup_task(id)?;
    ctx.check_connection_scope(task.connection_id)?;
    state.services.ops.backup.delete_task(id, &ctx.actor)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn post_backup_run(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_authenticated()?;
    let task = state.services.store.get_backup_task(id)?;
    ctx.check_connection_scope(task.connection_id)?;
    let history = state.services.ops.backup.run_task(id, &ctx.actor).await?;
    Ok(Json(serde_json::to_value(history).unwrap_or_else(|_| json!({}))))
}

async fn get_backup_history(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Query(query): Query<LimitQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    let task = state.services.store.get_backup_task(id)?;
    ctx.check_connection_scope(task.connection_id)?;
    let history = state
        .services
        .ops
        .backup
        .list_history(Some(id), query.limit.unwrap_or(100).min(1_000))?;
    Ok(Json(serde_json::to_value(history).unwrap_or_else(|_| json!([]))))
}

async fn get_scheduled_queries(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(query): Query<ScheduledQueryQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    if let Some(connection_id) = query.connection_id {
        ctx.check_connection_scope(connection_id)?;
    }
    let records = state
        .services
        .store
        .list_scheduled_queries(query.connection_id)?;
    let records: Vec<_> = records
        .into_iter()
        .filter(|record| ctx.allows_connection(record.connection_id))
        .collect();
    Ok(Json(serde_json::to_value(records).unwrap_or_else(|_| json!([]))))
}

async fn post_scheduled_query(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(mut request): Json<ScheduledQueryCreateRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_authenticated()?;
    ctx.check_connection_scope(request.connection_id)?;
    request.production_confirmation = request
        .production_confirmation
        .or_else(|| extract_production_confirmation(&headers));
    request.actor = Some(ctx.actor);
    let record = state.services.ops.scheduled_query.create(&request)?;
    Ok((
        StatusCode::CREATED,
        Json(serde_json::to_value(record).unwrap_or_else(|_| json!({}))),
    ))
}

async fn delete_scheduled_query(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_authenticated()?;
    let record = state.services.store.get_scheduled_query(id)?;
    ctx.check_connection_scope(record.connection_id)?;
    state.services.store.delete_scheduled_query(id)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn post_scheduled_query_run(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_authenticated()?;
    let record = state.services.store.get_scheduled_query(id)?;
    ctx.check_connection_scope(record.connection_id)?;
    let run = state
        .services
        .ops
        .scheduled_query
        .run_now(&record, &ctx.actor)
        .await?;
    Ok(Json(serde_json::to_value(run).unwrap_or_else(|_| json!({}))))
}

async fn get_scheduled_query_runs(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Query(query): Query<LimitQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    let record = state.services.store.get_scheduled_query(id)?;
    ctx.check_connection_scope(record.connection_id)?;
    let runs = state
        .services
        .store
        .list_scheduled_query_runs(id, query.limit.unwrap_or(100))?;
    Ok(Json(serde_json::to_value(runs).unwrap_or_else(|_| json!([]))))
}

async fn post_schema_diff(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(mut request): Json<SchemaDiffRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    ctx.check_connection_scope(request.source_connection_id)?;
    ctx.check_connection_scope(request.target_connection_id)?;
    request.actor = Some(ctx.actor);
    let response = state.services.ops.schema_diff.compare(&request).await?;
    Ok(Json(serde_json::to_value(response).unwrap_or_else(|_| json!({}))))
}

async fn get_schema_snapshots(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(query): Query<SchemaSnapshotQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    ctx.check_connection_scope(query.connection_id)?;
    let snapshots = state.services.ops.snapshots.timeline(
        query.connection_id,
        query.schema_name.as_deref(),
        query.limit.unwrap_or(100).min(200),
    )?;
    Ok(Json(serde_json::to_value(snapshots).unwrap_or_else(|_| json!([]))))
}

async fn post_schema_snapshot(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(request): Json<SchemaSnapshotCaptureRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    ctx.check_connection_scope(request.connection_id)?;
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
        "snapshot": snapshot,
        "warnings": warnings,
    })))
}

// ---------------------------------------------------------------------------
// Connections & Pools Handlers
// ---------------------------------------------------------------------------

async fn list_connections(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    let all = state.services.engine.list_connections()?;
    let filtered: Vec<_> = all
        .into_iter()
        .filter(|c| ctx.allows_connection(c.id))
        .collect();
    Ok(Json(serde_json::to_value(filtered).unwrap_or_else(|_| json!([]))))
}

async fn get_connection(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.check_connection_scope(id)?;
    let conn = state.services.engine.get_connection(id)?;
    Ok(Json(serde_json::to_value(conn).unwrap_or_else(|_| json!({}))))
}

async fn create_connection(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(req): Json<ConnectionRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_connection_admin(&state.services.store, None)?;
    let created = state.services.engine.create_connection(&req, &ctx.actor)?;
    Ok(Json(serde_json::to_value(created).unwrap_or_else(|_| json!({}))))
}

async fn update_connection(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(req): Json<ConnectionRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_connection_admin(&state.services.store, Some(id))?;
    let updated = state
        .services
        .engine
        .update_connection(id, &req, &ctx.actor)
        .await?;
    Ok(Json(serde_json::to_value(updated).unwrap_or_else(|_| json!({}))))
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
    ctx.check_connection_scope(id)?;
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

async fn test_draft_connection(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(req): Json<TestConnectionRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_authenticated()?;
    let res = state.services.engine.test_draft_connection(&req).await;
    Ok(Json(serde_json::to_value(res).unwrap_or_else(|_| json!({}))))
}

async fn get_server_info(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.check_connection_scope(id)?;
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
    ctx.check_connection_scope(id)?;
    let report = state.services.engine.capability_report(id).await?;
    Ok(Json(serde_json::to_value(report).unwrap_or_else(|_| json!({}))))
}

async fn get_pool_overview(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    let overview = state.services.engine.pool_overview().await;
    Ok(Json(serde_json::to_value(overview).unwrap_or_else(|_| json!({}))))
}

async fn evict_pool(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_connection_admin(&state.services.store, Some(id))?;
    let evicted = state.services.engine.close_pool(id, &ctx.actor).await;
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
    execution_id: Option<String>,
    timeout_secs: Option<u64>,
    #[serde(alias = "parameters")]
    params: Option<HashMap<String, CellValue>>,
    production_confirmation: Option<String>,
    #[serde(default)]
    unscoped_mutation_confirmed: bool,
}

fn serialize_sql_result(res: &zql_core::SqlResult) -> Value {
    let mut val = serde_json::to_value(res).unwrap_or_else(|_| json!({}));
    if let Some(obj) = val.as_object_mut() {
        obj.insert("resultSet".into(), json!(!res.columns.is_empty()));
        obj.insert("truncated".into(), json!(res.has_more));
    }
    val
}

async fn post_sql_query(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(req): Json<HttpSqlRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.check_connection_scope(req.connection_id)?;
    let prod_confirm = req
        .production_confirmation
        .or_else(|| extract_production_confirmation(&headers));

    let result = if req.offset.is_some() || req.page.is_some() || req.query.is_some() {
        let page_size = req.page_size.or(req.max_rows).unwrap_or(200);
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
                execution_id: req.execution_id,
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
                    execution_id: req.execution_id,
                    params: req.params,
                    production_confirmation: prod_confirm,
                    unscoped_mutation_confirmed: false,
                    actor: Some(ctx.actor),
                },
                true,
            )
            .await?
    };

    Ok(Json(serialize_sql_result(&result)))
}

async fn post_sql_execute(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(req): Json<HttpSqlRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.check_connection_scope(req.connection_id)?;
    let prod_confirm = req
        .production_confirmation
        .or_else(|| extract_production_confirmation(&headers));

    let result = state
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
                execution_id: req.execution_id,
                params: req.params,
                production_confirmation: prod_confirm,
                unscoped_mutation_confirmed: req.unscoped_mutation_confirmed,
                actor: Some(ctx.actor),
            },
            false,
        )
        .await?;

    Ok(Json(serialize_sql_result(&result)))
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
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.check_connection_scope(req.connection_id)?;
    let prod_confirm = req
        .production_confirmation
        .or_else(|| extract_production_confirmation(&headers));

    let res = state
        .services
        .engine
        .sql
        .execute_script(&SqlScriptRequest {
            connection_id: req.connection_id,
            script: req.sql,
            schema_name: req.schema_name,
            delimiter: req.delimiter,
            transaction_mode: req.transaction_mode.unwrap_or_default(),
            end_of_file_action: req.end_of_file_action.unwrap_or_default(),
            max_rows: req.max_rows,
            timeout_secs: req.timeout_secs,
            execution_id: req.execution_id,
            production_confirmation: prod_confirm,
            unscoped_mutation_confirmed: req.unscoped_mutation_confirmed,
            actor: Some(ctx.actor),
        })
        .await?;

    Ok(Json(serialize_script_response(&res)))
}

fn serialize_statement_results(items: &[zql_engine::SqlStatementResult]) -> Vec<Value> {
    items
        .iter()
        .map(|s| {
            let result_val = s
                .result
                .as_ref()
                .map(serialize_sql_result)
                .unwrap_or_else(|| {
                    json!({
                        "columns": [],
                        "rows": [],
                        "affectedRows": 0,
                        "elapsedMs": 0,
                        "resultSet": false,
                    })
                });
            json!({
                "index": s.index,
                "status": s.status,
                "errorMessage": s.error,
                "sql": s.sql,
                "startLine": s.start_line,
                "endLine": s.end_line,
                "result": result_val,
            })
        })
        .collect()
}

fn serialize_script_response(res: &zql_engine::SqlScriptResponse) -> Value {
    json!({
        "status": res.status,
        "elapsedMs": res.elapsed_ms,
        "executedCount": res.executed_count,
        "results": serialize_statement_results(&res.results),
        "transactionMessage": res.transaction_outcome,
        "notices": [],
    })
}

async fn post_sql_explain(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(req): Json<HttpSqlRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.check_connection_scope(req.connection_id)?;
    let prod_confirm = req
        .production_confirmation
        .or_else(|| extract_production_confirmation(&headers));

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
            execution_id: req.execution_id,
            params: req.params,
            production_confirmation: prod_confirm,
            unscoped_mutation_confirmed: false,
            actor: Some(ctx.actor),
        })
        .await?;

    let mut out = serialize_sql_result(&resp.result);
    if let Some(obj) = out.as_object_mut() {
        obj.insert(
            "insights".into(),
            serde_json::to_value(&resp.insights).unwrap_or_else(|_| json!([])),
        );
    }
    Ok(Json(out))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FormatSqlRequest {
    sql: String,
    db_type: Option<DbType>,
}

async fn post_sql_format(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(req): Json<FormatSqlRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_authenticated()?;
    let formatted = SqlFormatter::format(&req.sql, req.db_type.unwrap_or(DbType::PostgreSql));
    Ok(Json(json!({ "sql": formatted })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CancelExecutionBody {
    execution_id: String,
}

async fn post_sql_cancel_body(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(body): Json<CancelExecutionBody>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_authenticated()?;
    let ok = state.services.engine.executions.cancel(&body.execution_id).await;
    Ok(Json(json!({ "ok": ok })))
}

async fn post_sql_cancel_path(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_authenticated()?;
    let ok = state.services.engine.executions.cancel(&id).await;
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
    ctx.check_connection_scope(req.connection_id)?;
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
    Ok(Json(serde_json::to_value(info).unwrap_or_else(|_| json!({}))))
}

async fn enforce_tx_connection_scope(
    state: &ServerState,
    ctx: &crate::auth::AuthContext,
    tx_id: &str,
) -> Result<(), ZqlError> {
    ctx.require_authenticated()?;
    if !ctx.is_pat() {
        return Ok(());
    }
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
    if let Some(cid) = conn_id {
        ctx.check_connection_scope(cid)?;
    }
    Ok(())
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
    ctx.check_connection_scope(q.connection_id)?;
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
    #[serde(default)]
    unscoped_mutation_confirmed: bool,
}

async fn post_tx_execute(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<TxExecRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    enforce_tx_connection_scope(&state, &ctx, &id).await?;
    let mut resp = state
        .services
        .engine
        .sql
        .execute_in_transaction(&id, &req.sql, &ctx.actor, req.unscoped_mutation_confirmed)
        .await?;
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
    Ok(Json(json!({
        "status": resp.status,
        "elapsedMs": resp.elapsed_ms,
        "executedCount": resp.executed_count,
        "results": serialize_statement_results(&resp.results),
        "transactionMessage": Value::Null,
        "notices": [],
        "transaction": resp.transaction,
    })))
}

async fn post_tx_commit(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    enforce_tx_connection_scope(&state, &ctx, &id).await?;
    let info = state
        .services
        .engine
        .sql
        .finish_transaction(&id, true, &ctx.actor)
        .await?;
    if let Ok(mut guard) = state.tx_connections.write() {
        guard.remove(&id);
    }
    Ok(Json(serde_json::to_value(info).unwrap_or_else(|_| json!({}))))
}

async fn post_tx_rollback(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    enforce_tx_connection_scope(&state, &ctx, &id).await?;
    let info = state
        .services
        .engine
        .sql
        .finish_transaction(&id, false, &ctx.actor)
        .await?;
    if let Ok(mut guard) = state.tx_connections.write() {
        guard.remove(&id);
    }
    Ok(Json(serde_json::to_value(info).unwrap_or_else(|_| json!({}))))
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
    message: Option<String>,
}

impl From<&SqlFileExecutionRecord> for ScriptTaskResponse {
    fn from(r: &SqlFileExecutionRecord) -> Self {
        let failed = if r.status.eq_ignore_ascii_case("FAILED")
            || r.status.eq_ignore_ascii_case("PARTIAL_SUCCESS")
        {
            (r.statement_total - r.statement_done).max(1)
        } else {
            0
        };
        Self {
            id: r.id,
            status: r.status.clone(),
            phase: r.phase.clone(),
            statement_total: Some(r.statement_total),
            statement_current: r.statement_done,
            success_count: r.statement_done,
            failed_count: failed,
            message: r.message.clone(),
        }
    }
}

pub(crate) struct BackgroundScriptSpec {
    pub connection_id: i64,
    pub sql: String,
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
    let BackgroundScriptSpec {
        connection_id,
        sql,
        delimiter,
        tx_mode,
        eof_action,
        on_error,
        prod_confirm,
        unscoped_confirmed,
        actor,
        owner_agent_id,
    } = spec;
    let profile = state.services.store.get_connection(connection_id)?;
    let spans = SqlSplitter::split(&sql, profile.db_type, delimiter.as_deref());
    if spans.is_empty() {
        return Err(ZqlError::bad_request("SQL 脚本不能为空。"));
    }

    let mut worst = StatementKind::Query;
    let mut unscoped = Vec::new();
    for sp in &spans {
        let c = SqlClassifier::classify(&sp.sql, profile.db_type);
        if c.kind == StatementKind::Ddl {
            worst = StatementKind::Ddl;
        } else if c.kind == StatementKind::Mutation && worst == StatementKind::Query {
            worst = StatementKind::Mutation;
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
            format!("SQL 脚本 ({})", profile.name),
            spans.len() as u64,
        )
        .await?;
    let cancel = op_guard.cancel_token();

    let sql_dir = state.services.store.home().sql_files_dir();
    let _ = std::fs::create_dir_all(&sql_dir);
    let file_path = sql_dir.join(format!("script_{}.sql", Uuid::new_v4()));
    let _ = std::fs::write(&file_path, sql.as_bytes());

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
    let rec = state.services.store.create_sql_file_execution(&initial)?;
    if let Ok(mut guard) = state.script_op_ids.write() {
        guard.insert(rec.id, op_id.clone());
    }

    let services = state.services.clone();
    let script_op_ids = state.script_op_ids.clone();
    let mut bg_rec = rec.clone();
    let continue_on_error = on_error.eq_ignore_ascii_case("CONTINUE");
    let use_tx = tx_mode == ScriptTransactionMode::Script;

    tokio::spawn(async move {
        // Move RAII `OperationGuard` into task so slot is ALWAYS released even on panic
        let op_guard = op_guard;
        let exec_res: Result<(), ZqlError> = async {
            let (session, _tunnel) = services.engine.pools.open_dedicated(profile.id).await?;
            if use_tx {
                session.begin_transaction().await?;
            }
            let mut done = 0i64;
            let mut failed_any = false;
            for span in &spans {
                if cancel.is_cancelled() {
                    bg_rec.cancel_requested = true;
                    break;
                }
                let c = SqlClassifier::classify(&span.sql, profile.db_type);
                let res = if c.detailed_kind == DetailedStatementKind::Query {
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
                match res {
                    Ok(()) => {
                        done += 1;
                        bg_rec.statement_done = done;
                        let _ = services.store.update_sql_file_execution(&bg_rec);
                        op_guard
                            .update_progress(Some("EXECUTING"), done as u64, Some(spans.len() as u64))
                            .await;
                    }
                    Err(e) => {
                        failed_any = true;
                        bg_rec.failed_start_line = Some(span.start_line as i64);
                        bg_rec.failed_end_line = Some(span.end_line as i64);
                        bg_rec.failed_sql = Some(span.sql.clone());
                        bg_rec.message = Some(e.message);
                        if !continue_on_error {
                            if use_tx {
                                let _ = session.rollback_transaction().await;
                                bg_rec.rollback_count += 1;
                                bg_rec.transaction_outcome = Some("ROLLED_BACK".into());
                            }
                            bg_rec.status = "FAILED".into();
                            bg_rec.phase = Some("FAILED".into());
                            bg_rec.finished_at = Some(Utc::now().to_rfc3339());
                            let _ = services.store.update_sql_file_execution(&bg_rec);
                            return Ok(());
                        }
                    }
                }
            }
            if bg_rec.cancel_requested {
                if use_tx {
                    let _ = session.rollback_transaction().await;
                    bg_rec.rollback_count += 1;
                    bg_rec.transaction_outcome = Some("ROLLED_BACK".into());
                }
                bg_rec.status = "CANCELLED".into();
                bg_rec.phase = Some("CANCELLED".into());
                bg_rec.message = Some("脚本已被取消。".into());
            } else {
                if use_tx {
                    if eof_action == ScriptEofAction::Commit && !failed_any {
                        session.commit_transaction().await?;
                        bg_rec.commit_count += 1;
                        bg_rec.transaction_outcome = Some("COMMITTED".into());
                    } else {
                        let _ = session.rollback_transaction().await;
                        bg_rec.rollback_count += 1;
                        bg_rec.transaction_outcome = Some("ROLLED_BACK".into());
                    }
                }
                bg_rec.status = if failed_any {
                    "PARTIAL_SUCCESS".into()
                } else {
                    "SUCCESS".into()
                };
                bg_rec.phase = Some("DONE".into());
            }
            bg_rec.finished_at = Some(Utc::now().to_rfc3339());
            let _ = services.store.update_sql_file_execution(&bg_rec);
            Ok(())
        }
        .await;

        if let Err(err) = exec_res {
            bg_rec.status = "FAILED".into();
            bg_rec.phase = Some("FAILED".into());
            bg_rec.message = Some(err.message);
            bg_rec.finished_at = Some(Utc::now().to_rfc3339());
            let _ = services.store.update_sql_file_execution(&bg_rec);
        }
        if let Ok(mut guard) = script_op_ids.write() {
            guard.remove(&bg_rec.id);
        }
        op_guard.finish();
    });

    Ok(rec)
}

async fn post_script_submit(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(req): Json<ScriptSubmitBody>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.check_connection_scope(req.connection_id)?;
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
    let on_error = req.on_error.unwrap_or_else(|| "STOP".into());

    let rec = spawn_background_script(
        &state,
        BackgroundScriptSpec {
            connection_id: req.connection_id,
            sql: req.sql,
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

    let resp = ScriptTaskResponse::from(&rec);
    Ok(Json(serde_json::to_value(resp).unwrap_or_else(|_| json!({}))))
}

async fn get_script_status(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    let rec = state.services.store.get_sql_file_execution(id)?;
    ctx.check_connection_scope(rec.connection_id)?;
    let resp = ScriptTaskResponse::from(&rec);
    Ok(Json(serde_json::to_value(resp).unwrap_or_else(|_| json!({}))))
}

async fn post_script_cancel(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_authenticated()?;
    let mut rec = state.services.store.get_sql_file_execution(id)?;
    ctx.check_connection_scope(rec.connection_id)?;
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
    rec.cancel_requested = true;
    if rec.status == "RUNNING" {
        rec.status = "CANCELLED".into();
        rec.phase = Some("CANCELLED".into());
        rec.finished_at = Some(Utc::now().to_rfc3339());
    }
    let _ = state.services.store.update_sql_file_execution(&rec);
    let resp = ScriptTaskResponse::from(&rec);
    Ok(Json(serde_json::to_value(resp).unwrap_or_else(|_| json!({}))))
}

// ---------------------------------------------------------------------------
// Metadata Handlers
// ---------------------------------------------------------------------------

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct MetadataListQuery {
    schema: Option<String>,
    keyword: Option<String>,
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
    ctx.check_connection_scope(conn_id)?;
    let profile = state.services.engine.get_connection(conn_id)?;
    let namespaces = state.services.engine.metadata.list_namespaces(conn_id).await?;
    let page = q.page.unwrap_or(0);
    let page_size = q.page_size.unwrap_or(200);
    let obj_page = state
        .services
        .engine
        .metadata
        .list_objects_page(
            conn_id,
            q.schema.as_deref(),
            q.keyword.as_deref(),
            None,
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
    ctx.check_connection_scope(conn_id)?;
    let profile = state.services.engine.get_connection(conn_id)?;
    let namespaces = state.services.engine.metadata.list_namespaces(conn_id).await?;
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
    ctx.check_connection_scope(conn_id)?;
    let obj_page = state
        .services
        .engine
        .metadata
        .list_objects_page(
            conn_id,
            q.schema.as_deref(),
            q.keyword.as_deref(),
            None,
            q.page.unwrap_or(0),
            q.page_size.unwrap_or(200),
        )
        .await?;
    Ok(Json(serde_json::to_value(obj_page).unwrap_or_else(|_| json!({}))))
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
    ctx.check_connection_scope(conn_id)?;
    let detail = state
        .services
        .engine
        .metadata
        .object_detail(conn_id, q.schema_name.as_deref(), &q.object_name)
        .await?;
    Ok(Json(serde_json::to_value(detail).unwrap_or_else(|_| json!({}))))
}

async fn get_metadata_ddl(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(conn_id): Path<i64>,
    Query(q): Query<ObjectTargetQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.check_connection_scope(conn_id)?;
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
    ctx.check_connection_scope(conn_id)?;
    let hits = state
        .services
        .engine
        .metadata
        .search_objects(conn_id, q.schema.as_deref(), &q.keyword, q.limit.unwrap_or(50))
        .await?;
    let total = hits.len();
    Ok(Json(json!({
        "hits": hits,
        "items": hits,
        "total": total,
        "truncated": false,
    })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MetadataSchemaQuery {
    schema_name: Option<String>,
}

async fn get_metadata_completion_catalog(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(conn_id): Path<i64>,
    Query(q): Query<MetadataSchemaQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.check_connection_scope(conn_id)?;
    let catalog = state
        .services
        .engine
        .metadata
        .completion_catalog(conn_id, q.schema_name.as_deref())
        .await?;
    Ok(Json(serde_json::to_value(catalog).unwrap_or_else(|_| json!({}))))
}

async fn get_metadata_schema_diagram(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(conn_id): Path<i64>,
    Query(q): Query<MetadataSchemaQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.check_connection_scope(conn_id)?;
    let diagram = state
        .services
        .engine
        .metadata
        .schema_diagram(conn_id, q.schema_name.as_deref())
        .await?;
    Ok(Json(serde_json::to_value(diagram).unwrap_or_else(|_| json!({}))))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MetadataRowCountQuery {
    schema_name: Option<String>,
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
    ctx.check_connection_scope(conn_id)?;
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
    Ok(Json(json!({ "rowCount": count, "tableName": q.table_name })))
}

async fn get_metadata_table_properties(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(conn_id): Path<i64>,
    Query(q): Query<ObjectTargetQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.check_connection_scope(conn_id)?;
    let properties = state
        .services
        .engine
        .metadata
        .inspect_mysql_table_properties(conn_id, q.schema_name.as_deref(), &q.object_name)
        .await?;
    Ok(Json(serde_json::to_value(properties).unwrap_or_else(|_| json!({}))))
}

async fn get_metadata_oracle_storage(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(conn_id): Path<i64>,
    Query(q): Query<ObjectTargetQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.check_connection_scope(conn_id)?;
    let storage = state
        .services
        .engine
        .metadata
        .inspect_oracle_table_storage(conn_id, q.schema_name.as_deref(), &q.object_name)
        .await?;
    Ok(Json(serde_json::to_value(storage).unwrap_or_else(|_| json!({}))))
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
    target_table_parts: Option<Vec<String>>,
    #[serde(default)]
    csv_bom: bool,
    max_rows: Option<usize>,
    production_confirmation: Option<String>,
}

async fn post_sql_export(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(req): Json<HttpSqlExportRequest>,
) -> ApiResult<Response> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.check_connection_scope(req.connection_id)?;
    let format = parse_export_format(&req.format)?;
    let target_table = req.target_table.or_else(|| {
        req.target_table_parts
            .filter(|p| !p.is_empty())
            .map(|p| p.join("."))
    });
    let prod_confirm = req
        .production_confirmation
        .or_else(|| extract_production_confirmation(&headers));

    let artifact = state
        .services
        .engine
        .data_edit
        .export_query(&QueryExportRequest {
            connection_id: req.connection_id,
            schema_name: req.schema_name,
            sql: req.sql,
            format,
            target_table,
            csv_bom: req.csv_bom,
            max_rows: req.max_rows,
            production_confirmation: prod_confirm,
            actor: Some(ctx.actor),
        })
        .await?;

    Ok(build_export_response(artifact))
}

async fn get_table_data(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(mut request): Query<TableDataRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.check_connection_scope(request.connection_id)?;
    request.actor = Some(ctx.actor);
    let page = state.services.engine.data_edit.browse_table(&request).await?;
    Ok(Json(serde_json::to_value(page).unwrap_or_else(|_| json!({}))))
}

async fn post_table_data(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(mut request): Json<TableDataRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.check_connection_scope(request.connection_id)?;
    request.actor = Some(ctx.actor);
    let page = state.services.engine.data_edit.browse_table(&request).await?;
    Ok(Json(serde_json::to_value(page).unwrap_or_else(|_| json!({}))))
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
    ctx.check_connection_scope(query.connection_id)?;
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
    Ok(Json(json!({ "rowCount": count, "tableName": query.table_name })))
}

async fn post_data_preview(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(batch): Json<DataChangeBatch>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.check_connection_scope(batch.connection_id)?;
    let preview = state
        .services
        .engine
        .data_edit
        .preview_changes(&batch)
        .await?;
    Ok(Json(serde_json::to_value(preview).unwrap_or_else(|_| json!({}))))
}

async fn post_data_commit(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(mut batch): Json<DataChangeBatch>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.check_connection_scope(batch.connection_id)?;
    batch.production_confirmation = batch
        .production_confirmation
        .or_else(|| extract_production_confirmation(&headers));
    batch.actor = Some(ctx.actor);
    let response = state
        .services
        .engine
        .data_edit
        .commit_changes(&batch)
        .await?;
    Ok(Json(serde_json::to_value(response).unwrap_or_else(|_| json!({}))))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConflictRowRequest {
    connection_id: i64,
    schema_name: Option<String>,
    table_name: String,
    row_locator: String,
}

async fn post_data_conflict_row(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(request): Json<ConflictRowRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.check_connection_scope(request.connection_id)?;
    let row = state
        .services
        .engine
        .data_edit
        .fetch_conflict_row(
            request.connection_id,
            request.schema_name.as_deref(),
            &request.table_name,
            &request.row_locator,
            &ctx.actor,
        )
        .await?;
    Ok(Json(json!({ "row": row })))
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
    ctx.check_connection_scope(req.query.connection_id)?;
    let format = parse_export_format(&req.format)?;
    let prod_confirm = req
        .production_confirmation
        .or_else(|| extract_production_confirmation(&headers));

    let artifact = state
        .services
        .engine
        .data_edit
        .export_table(&TableExportRequest {
            connection_id: req.query.connection_id,
            schema_name: req.query.schema_name,
            table_name: req.query.table_name,
            format,
            query: TableQuery {
                filters: req.query.filters,
                sorts: req.query.sorts,
                filter_logic: req.query.filter_logic,
            },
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
        other => Err(ZqlError::bad_request(format!(
            "不支持的导出格式「{other}」（支持 csv/json/sql/xml/markdown/xlsx）。"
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
        .insert("x-export-truncated", HeaderValue::from_static("false"));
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

async fn get_active_operations(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(q): Query<ActiveOpsQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    if let Some(cid) = q.connection_id {
        ctx.check_connection_scope(cid)?;
    }
    let snap = state.services.ops.coordinator.snapshot(q.connection_id).await;
    Ok(Json(serde_json::to_value(snap).unwrap_or_else(|_| json!({}))))
}

async fn stream_active_operations(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(q): Query<ActiveOpsQuery>,
) -> ApiResult<Sse<impl Stream<Item = Result<Event, Infallible>>>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    if let Some(cid) = q.connection_id {
        ctx.check_connection_scope(cid)?;
    }

    let initial = state.services.ops.coordinator.snapshot(q.connection_id).await;
    let rx = state.services.subscribe_events();
    let filter_conn = q.connection_id;

    let initial_data = serde_json::to_string(&initial).unwrap_or_else(|_| "{}".into());
    let first = futures::stream::once(async move {
        Ok::<Event, Infallible>(Event::default().event("operations").data(initial_data))
    });

    let rest = futures::stream::unfold(rx, move |mut rx| async move {
        loop {
            match rx.recv().await {
                Ok(BackendEvent::OperationsChanged(mut snap)) => {
                    if let Some(cid) = filter_conn {
                        snap.items.retain(|i| i.connection_id == Some(cid));
                        snap.total = snap.items.len();
                    }
                    let data = serde_json::to_string(&snap).unwrap_or_else(|_| "{}".into());
                    let ev = Event::default().event("operations").data(data);
                    return Some((Ok::<Event, Infallible>(ev), rx));
                }
                Ok(_) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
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
