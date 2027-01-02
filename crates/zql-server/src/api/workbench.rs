//! Extended workbench REST endpoints:
//! - `GET/PUT /api/preferences` (per-user isolated in Web/Local mode, `<home>/preferences.json` in Desktop mode)
//! - `GET /api/operations/active`, `POST /api/operations/{op_id}/cancel` (generalized per-`OperationKind` RBAC)
//! - `POST /api/connections/pools/reap`
//! - `POST /api/system/drivers/install` (background `DriverInstall` task + audit)
//! - `POST /api/data/table/import` (4 formats: `csv | json | xlsx | sql`, preview or execute via `ExecutionGuard`)
//! - `POST /api/metadata/{conn_id}/invalidate`, `GET /api/metadata/{conn_id}/objects/complete`, `GET /api/metadata/{conn_id}/objects/remarks`
//! - Anti-exfiltration credential backfill helper for `POST /api/connections/test` with `connectionId`

use super::*;
use crate::i18n::api::format_driver_install_jdbc_title;
use zql_core::ImportConflictMode;
use zql_engine::{ImportFormat, ImportRequest};
pub(super) use zql_ops::resolve_connection_draft_test_credentials;
use zql_store::{PreferencesStore, UserPreferences};

// ---------------------------------------------------------------------------
// Preferences (`GET/PUT /api/preferences`)
// ---------------------------------------------------------------------------

fn preferences_store_for_caller(state: &ServerState, ctx: &AuthContext) -> PreferencesStore {
    let home = state.services.store.home();
    if let Some(ref user) = ctx.user {
        PreferencesStore::for_user(home, user.id)
    } else {
        PreferencesStore::from_home(home)
    }
}

pub(super) async fn get_preferences(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> ApiResult<Json<UserPreferences>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    let pref_store = preferences_store_for_caller(&state, &ctx);
    let prefs = state.run_blocking(move || pref_store.load()).await?;
    Ok(Json(prefs))
}

pub(super) async fn put_preferences(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(mut prefs): Json<UserPreferences>,
) -> ApiResult<Json<UserPreferences>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_non_pat()?;
    prefs.normalize();
    let pref_store = preferences_store_for_caller(&state, &ctx);
    let saved = state
        .run_blocking(move || {
            pref_store.save(&prefs)?;
            Ok(prefs)
        })
        .await?;
    Ok(Json(saved))
}

// ---------------------------------------------------------------------------
// Generalized Active Operations & Unified Cancel
// ---------------------------------------------------------------------------

/// Filter `ActiveOperationsSnapshot` by fine-grained per-`OperationKind` permissions so non-backup
/// users can observe their own SQL script / scheduled export operations without requiring
/// `Perm::BackupRestore`.
pub(super) fn visible_general_operations(
    state: &ServerState,
    ctx: &AuthContext,
    mut snap: zql_ops::ActiveOperationsSnapshot,
    filter: Option<i64>,
) -> zql_ops::ActiveOperationsSnapshot {
    let store = &state.services.store;
    snap.items.retain(|item| match item.kind {
        OperationKind::DriverInstall => filter.is_none() && ctx.is_admin(),
        OperationKind::SqlFile | OperationKind::CommandWindow => match item.connection_id {
            Some(cid) => {
                filter.is_none_or(|f| f == cid)
                    && (ctx.has_permissions(store, cid, &[Perm::Query])
                        || ctx.has_permissions(store, cid, &[Perm::DataWrite]))
            }
            None => filter.is_none() && ctx.is_admin(),
        },
        OperationKind::DataTransfer => match item.connection_id {
            Some(cid) => {
                filter.is_none_or(|f| f == cid)
                    && (ctx.has_permissions(store, cid, &[Perm::DataWrite])
                        || ctx.has_permissions(store, cid, &[Perm::Export]))
            }
            None => filter.is_none() && ctx.is_admin(),
        },
        OperationKind::ScheduledQuery => match item.connection_id {
            Some(cid) => {
                filter.is_none_or(|f| f == cid)
                    && ctx.has_permissions(store, cid, &[Perm::Query, Perm::Export])
            }
            None => filter.is_none() && ctx.is_admin(),
        },
        OperationKind::Backup | OperationKind::Restore | OperationKind::Migration => {
            match item.connection_id {
                Some(cid) => {
                    filter.is_none_or(|f| f == cid)
                        && ctx.has_permissions(store, cid, &[Perm::BackupRestore])
                }
                None => filter.is_none() && ctx.is_admin(),
            }
        }
    });
    zql_ops::ActiveOperationsSnapshot::from_items(snap.items)
}

pub(super) async fn get_all_active_operations(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(q): Query<ActiveOpsQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    if let Some(cid) = q.connection_id {
        ctx.check_any_connection_permission(&state.services.store, cid)?;
    }
    let snap = state
        .services
        .ops
        .coordinator
        .snapshot(q.connection_id)
        .await;
    let snap = visible_general_operations(&state, &ctx, snap, q.connection_id);
    Ok(Json(
        serde_json::to_value(snap).unwrap_or_else(|_| json!({})),
    ))
}

pub(super) async fn post_cancel_operation(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(op_id): Path<String>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_authenticated()?;
    let trimmed = op_id.trim();
    if trimmed.is_empty() {
        return Err(ZqlError::bad_request(ApiMsg::OperationCancelDenied.text()).into());
    }

    let Some(op) = state.services.ops.coordinator.get_active_operation(trimmed) else {
        if !ctx.is_admin() {
            return Err(ZqlError::forbidden(
                ErrorCode::AccessDenied,
                ApiMsg::OperationCancelDenied.text(),
            )
            .into());
        }
        return Ok(Json(json!({
            "ok": false,
            "cancelled": false,
            "operationId": trimmed,
        })));
    };

    match op.kind {
        OperationKind::DriverInstall => {
            ctx.require_admin()?;
        }
        OperationKind::Backup => {
            let cid = op.connection_id.ok_or_else(|| {
                ZqlError::forbidden(ErrorCode::AccessDenied, ApiMsg::OperationCancelDenied.text())
            })?;
            ctx.require_permissions(&state.services.store, cid, &[Perm::BackupRestore])?;
            if let Some(task_id) = trimmed
                .strip_prefix("backup:")
                .and_then(|rest| rest.split(':').next())
                .and_then(|s| s.parse::<i64>().ok())
            {
                let _ = state.services.store.request_backup_task_cancel(task_id);
            }
        }
        OperationKind::Restore => {
            let cid = op.connection_id.ok_or_else(|| {
                ZqlError::forbidden(ErrorCode::AccessDenied, ApiMsg::OperationCancelDenied.text())
            })?;
            ctx.require_permissions(&state.services.store, cid, &[Perm::BackupRestore])?;
            if let Some(job_id) = trimmed
                .strip_prefix("restore:")
                .and_then(|s| s.parse::<i64>().ok())
            {
                let job = state.services.store.get_restore_job(job_id)?;
                if ctx.auth_type != "DISABLED" && job.actor != ctx.actor {
                    ctx.require_admin()?;
                }
                let _ = state.services.ops.restore.cancel_restore_job(job_id).await?;
                let _ = crate::security::append_audit_with_context(
                    &state.services.store,
                    zql_store::NewAuditEvent {
                        actor: ctx.actor,
                        action: "OPERATION_CANCEL".into(),
                        connection_id: Some(cid),
                        target: Some(format!("operation:{trimmed}")),
                        detail: Some("kind=RESTORE, cancelled=true".into()),
                        ..Default::default()
                    },
                );
                return Ok(Json(json!({
                    "ok": true,
                    "cancelled": true,
                    "operationId": trimmed,
                })));
            } else if ctx.auth_type != "DISABLED" {
                ctx.require_admin()?;
            }
        }
        OperationKind::Migration => {
            let migration_job_id = trimmed
                .strip_prefix("migration-job-")
                .or_else(|| trimmed.strip_prefix("migration-export-"))
                .or_else(|| trimmed.strip_prefix("migration-import-"))
                .and_then(|s| s.parse::<i64>().ok());
            if let Some(job_id) = migration_job_id {
                let job = state.services.ops.migration.get_job(job_id)?;
                check_migration_access(&state, &ctx, &job)?;
                if ctx.auth_type != "DISABLED" && job.actor != ctx.actor {
                    ctx.require_admin()?;
                }
                let cancelled = state.services.ops.migration.cancel_job(job_id).await
                    || state.services.ops.coordinator.cancel(trimmed).await;
                let _ = crate::security::append_audit_with_context(
                    &state.services.store,
                    zql_store::NewAuditEvent {
                        actor: ctx.actor,
                        action: "OPERATION_CANCEL".into(),
                        connection_id: op.connection_id,
                        target: Some(format!("operation:{trimmed}")),
                        detail: Some(format!("kind=MIGRATION, cancelled={cancelled}")),
                        ..Default::default()
                    },
                );
                return Ok(Json(json!({
                    "ok": cancelled,
                    "cancelled": cancelled,
                    "operationId": trimmed,
                })));
            }
            if ctx.auth_type != "DISABLED" {
                ctx.require_admin()?;
            } else {
                match op.connection_id {
                    Some(cid) => {
                        ctx.require_permissions(&state.services.store, cid, &[Perm::BackupRestore])?;
                    }
                    None => ctx.require_admin()?,
                }
            }
        }
        OperationKind::ScheduledQuery => {
            let cid = op.connection_id.ok_or_else(|| {
                ZqlError::forbidden(ErrorCode::AccessDenied, ApiMsg::OperationCancelDenied.text())
            })?;
            ctx.require_permissions(&state.services.store, cid, &[Perm::Query, Perm::Export])?;
        }
        OperationKind::SqlFile | OperationKind::CommandWindow => {
            let cid = op.connection_id.ok_or_else(|| {
                ZqlError::forbidden(ErrorCode::AccessDenied, ApiMsg::OperationCancelDenied.text())
            })?;
            if trimmed.starts_with("routine:") {
                ctx.require_permissions(&state.services.store, cid, &[Perm::DataWrite])?;
            } else if !ctx.has_permissions(&state.services.store, cid, &[Perm::Query])
                && !ctx.has_permissions(&state.services.store, cid, &[Perm::DataWrite])
            {
                ctx.require_permissions(&state.services.store, cid, &[Perm::Query])?;
            }
            let exec_id = trimmed
                .strip_prefix("script:")
                .or_else(|| trimmed.strip_prefix("sqlfile:"))
                .or_else(|| trimmed.strip_prefix("cmd:"))
                .and_then(|s| s.parse::<i64>().ok())
                .or_else(|| {
                    state.script_op_ids.read().ok().and_then(|ids| {
                        ids.iter()
                            .find_map(|(&eid, oid)| (oid == trimmed).then_some(eid))
                    })
                });
            if let Some(exec_id) = exec_id {
                match state.services.store.get_sql_file_execution(exec_id) {
                    Ok(rec) => {
                        if ctx.auth_type != "DISABLED" && rec.actor != ctx.actor {
                            ctx.require_admin()?;
                        }
                        let _ = state.services.store.request_sql_file_cancel(exec_id);
                    }
                    Err(_) => {
                        if ctx.auth_type != "DISABLED" {
                            ctx.require_admin()?;
                        }
                    }
                }
            } else if ctx.auth_type != "DISABLED" {
                ctx.require_admin()?;
            }
        }
        OperationKind::DataTransfer => {
            let cid = op.connection_id.ok_or_else(|| {
                ZqlError::forbidden(ErrorCode::AccessDenied, ApiMsg::OperationCancelDenied.text())
            })?;
            ctx.require_permissions(&state.services.store, cid, &[Perm::DataWrite])?;
        }
    }

    let cancelled = state.services.ops.coordinator.cancel(trimmed).await;
    let _ = crate::security::append_audit_with_context(
        &state.services.store,
        zql_store::NewAuditEvent {
            actor: ctx.actor,
            action: "OPERATION_CANCEL".into(),
            connection_id: op.connection_id,
            target: Some(format!("operation:{trimmed}")),
            detail: Some(format!("kind={:?}, cancelled={cancelled}", op.kind)),
            ..Default::default()
        },
    );
    Ok(Json(json!({
        "ok": cancelled,
        "cancelled": cancelled,
        "operationId": trimmed,
    })))
}

// ---------------------------------------------------------------------------
// Pool Idle Resource Reaping (`POST /api/connections/pools/reap`)
// ---------------------------------------------------------------------------

pub(super) async fn post_reap_pools(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_admin()?;
    let (reaped_sessions, reaped_pools, reaped_agents) =
        state.services.engine.reap_idle_resources().await;
    let _ = crate::security::append_audit_with_context(
        &state.services.store,
        zql_store::NewAuditEvent {
            actor: ctx.actor,
            action: "CONNECTION_POOL_REAP".into(),
            connection_id: None,
            target: Some("global:pools".into()),
            detail: Some(format!(
                "sessions={reaped_sessions}, pools={reaped_pools}, agents={reaped_agents}"
            )),
            ..Default::default()
        },
    );
    Ok(Json(json!({
        "ok": true,
        "reapedSessions": reaped_sessions,
        "reapedPools": reaped_pools,
        "reapedAgents": reaped_agents,
    })))
}

// ---------------------------------------------------------------------------
// On-demand JDBC Driver / Managed JRE Installation (`POST /api/system/drivers/install`)
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SystemDriverInstallRequest {
    db_type: Option<DbType>,
    component: Option<String>,
}

enum DriverInstallTarget {
    Jdbc(DbType),
    ManagedJre,
}

pub(super) async fn post_system_driver_install(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(req): Json<SystemDriverInstallRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_admin()?;

    let comp = req
        .component
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);

    let target = match comp.as_deref() {
        Some("jre") => DriverInstallTarget::ManagedJre,
        None | Some("jdbc") => {
            let db_type = req
                .db_type
                .ok_or_else(|| ZqlError::bad_request(ApiMsg::DriverInstallTargetRequired.text()))?;
            if zql_engine::drivers::components::default_maven_artifact(db_type).is_none() {
                return Err(ZqlError::bad_request(ApiMsg::DriverInstallNotJdbcManaged.text()).into());
            }
            DriverInstallTarget::Jdbc(db_type)
        }
        Some(_) => {
            return Err(
                ZqlError::bad_request(ApiMsg::DriverInstallUnsupportedComponent.text()).into(),
            );
        }
    };

    let req_locale = current_locale();
    let (op_id, title, audit_target, comp_label, db_type_val) = match target {
        DriverInstallTarget::Jdbc(db) => (
            format!("driver-{}", db.code()),
            format_driver_install_jdbc_title(db.label_for(req_locale)),
            format!("driver:jdbc:{}", db.code()),
            "jdbc",
            Some(db),
        ),
        DriverInstallTarget::ManagedJre => (
            "driver-jre".to_string(),
            ApiMsg::DriverInstallJreTitle.text().to_string(),
            "driver:jre:managed".to_string(),
            "jre",
            None,
        ),
    };

    let guard = state
        .services
        .ops
        .coordinator
        .register_guarded(&op_id, OperationKind::DriverInstall, None, title, 0)
        .await?;

    let audit_ctx = crate::security::current_audit_context();
    let _ = crate::security::append_audit_with_context(
        &state.services.store,
        zql_store::NewAuditEvent {
            actor: ctx.actor.clone(),
            action: "DRIVER_INSTALL_START".into(),
            connection_id: None,
            target: Some(audit_target.clone()),
            detail: Some(format!("component={comp_label}, operationId={op_id}")),
            ..Default::default()
        },
    );

    let services = state.services.clone();
    let actor = ctx.actor;
    let op_id_bg = op_id.clone();
    let task_fut = async move {
        let cancel = guard.cancel_token();
        let (tx, mut rx) = tokio::sync::watch::channel(String::from("PREPARING"));
        let coord_for_progress = services.ops.coordinator.clone();
        let op_id_for_progress = op_id_bg.clone();
        let progress_task = tokio::spawn(async move {
            while rx.changed().await.is_ok() {
                let phase = rx.borrow_and_update().clone();
                coord_for_progress
                    .update_progress(&op_id_for_progress, Some(&phase), 0, None)
                    .await;
            }
        });

        let install_outcome: Result<Result<usize, ZqlError>, ()> = match target {
            DriverInstallTarget::Jdbc(db) => {
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => Err(()),
                    res = services.engine.install_jdbc_driver(db, &tx) => Ok(res.map(|v| v.len())),
                }
            }
            DriverInstallTarget::ManagedJre => {
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => Err(()),
                    res = services.engine.install_managed_jre(&tx) => Ok(res.map(|_| 1)),
                }
            }
        };

        drop(tx);
        let _ = progress_task.await;
        drop(guard);

        let (action, detail) = match install_outcome {
            Err(()) => (
                "DRIVER_INSTALL_CANCELLED",
                format!("component={comp_label}, operationId={op_id_bg}, outcome=cancelled"),
            ),
            Ok(Ok(count)) => {
                let _ = services.engine.driver_runtime_summary().await;
                (
                    "DRIVER_INSTALL_COMPLETE",
                    format!(
                        "component={comp_label}, operationId={op_id_bg}, componentsReady={count}"
                    ),
                )
            }
            Ok(Err(err)) => (
                "DRIVER_INSTALL_FAILED",
                format!(
                    "component={comp_label}, operationId={op_id_bg}, errorCode={:?}",
                    err.code
                ),
            ),
        };
        let _ = crate::security::append_audit_with_context(
            &services.store,
            zql_store::NewAuditEvent {
                actor,
                action: action.into(),
                connection_id: None,
                target: Some(audit_target),
                detail: Some(detail),
                ..Default::default()
            },
        );
    };

    let localized = with_locale_async(req_locale, task_fut);
    if let Some(audit_ctx) = audit_ctx {
        tokio::spawn(crate::security::scope_audit_context(audit_ctx, localized));
    } else {
        tokio::spawn(localized);
    }

    Ok((
        StatusCode::ACCEPTED,
        Json(json!({
            "operationId": op_id,
            "kind": "DRIVER_INSTALL",
            "status": "RUNNING",
            "component": comp_label,
            "dbType": db_type_val,
        })),
    ))
}

// ---------------------------------------------------------------------------
// 4-Format Direct Table Import / Preview (`POST /api/data/table/import`)
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct TableDirectImportRequest {
    connection_id: i64,
    schema_name: Option<String>,
    table_name: String,
    format: String,
    #[serde(default)]
    conflict_mode: ImportConflictMode,
    content: Option<String>,
    content_base64: Option<String>,
    #[serde(default)]
    preview_only: bool,
    production_confirmation: Option<String>,
}

const MAX_DIRECT_IMPORT_BYTES: usize = 16 * 1024 * 1024;

fn parse_import_format(raw: &str) -> Result<ImportFormat, ZqlError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "csv" => Ok(ImportFormat::Csv),
        "json" => Ok(ImportFormat::Json),
        "xlsx" => Ok(ImportFormat::Xlsx),
        "sql" => Ok(ImportFormat::Sql),
        _ => Err(ZqlError::bad_request(
            ApiMsg::TableImportUnsupportedFormat.text(),
        )),
    }
}

pub(super) async fn post_table_import(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(req): Json<TableDirectImportRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_permissions(
        &state.services.store,
        req.connection_id,
        &[Perm::Query, Perm::DataWrite],
    )?;

    let table_name = req.table_name.trim().to_string();
    if table_name.is_empty() {
        return Err(ZqlError::bad_request(ApiMsg::ImportTargetTableRequired.text()).into());
    }
    let format = parse_import_format(&req.format)?;

    let payload = if let Some(b64) = req.content_base64.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        base64::engine::general_purpose::STANDARD
            .decode(b64)
            .map_err(|_| ZqlError::bad_request(ApiMsg::TableImportInvalidBase64.text()))?
    } else if let Some(text) = req.content.filter(|s| !s.is_empty()) {
        text.into_bytes()
    } else {
        return Err(ZqlError::bad_request(ApiMsg::TableImportPayloadRequired.text()).into());
    };

    if payload.is_empty() {
        return Err(ZqlError::bad_request(ApiMsg::TableImportPayloadRequired.text()).into());
    }
    if payload.len() > MAX_DIRECT_IMPORT_BYTES {
        return Err(ZqlError::new(
            413,
            ErrorCode::SqlFileTooLarge,
            ApiMsg::TableImportPayloadTooLarge.text(),
        )
        .into());
    }

    if format == ImportFormat::Sql {
        let sql_text = std::str::from_utf8(&payload)
            .map_err(|_| ZqlError::bad_request(ApiMsg::TableImportInvalidBase64.text()))?;
        authorize_sql(&state, &ctx, req.connection_id, sql_text, None)?;
    }

    let prod_confirm = req
        .production_confirmation
        .or_else(|| extract_production_confirmation(&headers));

    let import_req = ImportRequest {
        connection_id: req.connection_id,
        schema_name: req
            .schema_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned),
        table_name,
        format,
        conflict_mode: req.conflict_mode,
        payload,
        production_confirmation: prod_confirm,
        actor: Some(ctx.actor),
    };

    if req.preview_only {
        let (statements, row_count) = state
            .services
            .engine
            .import
            .generate_import_statements(&import_req)
            .await?;
        let statement_count = statements.len();
        let truncated = statement_count > 50;
        let preview: Vec<String> = statements.into_iter().take(50).collect();
        return Ok(Json(json!({
            "previewOnly": true,
            "statementCount": statement_count,
            "rowCount": row_count,
            "statements": preview,
            "truncated": truncated,
        })));
    }

    let result = state
        .services
        .engine
        .import
        .execute_import(&import_req)
        .await?;
    Ok(Json(serde_json::to_value(result).unwrap_or_else(|_| json!({}))))
}

// ---------------------------------------------------------------------------
// Metadata Cache Invalidation, Complete Catalog & Object Remarks
// ---------------------------------------------------------------------------

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(super) struct MetadataInvalidateBody {
    #[serde(alias = "schema")]
    schema_name: Option<String>,
}

pub(super) async fn post_metadata_invalidate(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(conn_id): Path<i64>,
    body: Option<Json<MetadataInvalidateBody>>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_permissions(&state.services.store, conn_id, &[Perm::ViewMetadata])?;
    let schema_name = body
        .and_then(|Json(b)| b.schema_name)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if let Some(ref schema) = schema_name {
        state
            .services
            .engine
            .metadata
            .invalidate_schema(conn_id, Some(schema))
            .await;
    } else {
        state
            .services
            .engine
            .metadata
            .invalidate_connection(conn_id)
            .await;
    }
    Ok(Json(json!({ "ok": true, "schemaName": schema_name })))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(super) struct MetadataCompleteQuery {
    #[serde(alias = "schema")]
    schema_name: Option<String>,
    #[serde(default)]
    refresh: bool,
}

pub(super) async fn get_metadata_complete_catalog(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(conn_id): Path<i64>,
    Query(q): Query<MetadataCompleteQuery>,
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
        .list_complete_schema_catalog(conn_id, q.schema_name.as_deref())
        .await?;
    Ok(Json(json!({
        "schemaName": catalog.schema_name,
        "objects": catalog.objects.as_ref(),
        "schemaObjects": catalog.schema_objects.as_ref(),
    })))
}

pub(super) async fn get_metadata_object_remarks(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(conn_id): Path<i64>,
    Query(q): Query<MetadataCompleteQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_permissions(&state.services.store, conn_id, &[Perm::ViewMetadata])?;
    let remarks = state
        .services
        .engine
        .metadata
        .list_object_remarks(conn_id, q.schema_name.as_deref())
        .await?;
    Ok(Json(json!({
        "schemaName": q.schema_name,
        "remarks": remarks,
    })))
}
