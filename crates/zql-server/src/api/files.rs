use super::*;
use crate::auth::AuthContext;
use crate::i18n::api::{
    format_flush_sql_file_failed, format_publish_sql_file_failed,
    format_read_upload_stream_failed, format_update_sql_file_mode_failed,
    format_write_sql_file_failed,
};
use axum::body::{Body, Bytes};
use futures::StreamExt;
use std::sync::Arc;
use tokio::io::AsyncWriteExt;
use zql_core::{ImportConflictMode, ZqlResult};
use zql_engine::{ImportFormat, ImportRequest};
use zql_ops::sql_file::{
    CommandWindowRequest, StreamingSqlFileReader, compute_file_checksum_and_charset,
};

const MAX_STREAMING_SQL_UPLOAD_BYTES: u64 = 512 * 1024 * 1024; // 512 MiB

pub(super) fn can_access_file(
    state: &ServerState,
    ctx: &AuthContext,
    rec: &SqlFileExecutionRecord,
) -> bool {
    if !ctx.authenticated {
        return false;
    }
    if rec.actor != ctx.actor && !ctx.is_admin() {
        return false;
    }
    ctx.has_permissions(&state.services.store, rec.connection_id, &[Perm::Query])
}

pub(super) fn check_file(
    state: &ServerState,
    ctx: &AuthContext,
    rec: &SqlFileExecutionRecord,
) -> ZqlResult<()> {
    ctx.require_authenticated()?;
    if rec.actor != ctx.actor && !ctx.is_admin() {
        return Err(ZqlError::forbidden(
            ErrorCode::AccessDenied,
            ApiMsg::CannotAccessOthersTask.text(),
        ));
    }
    ctx.require_permissions(&state.services.store, rec.connection_id, &[Perm::Query])
}

pub(super) fn parse_compilation_errors_value(raw: Option<&str>) -> Value {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return json!([]);
    };
    if let Ok(parsed) = serde_json::from_str::<Value>(s) {
        return parsed;
    }
    json!(s.lines().collect::<Vec<_>>())
}

pub(super) fn file_view_with_job(
    rec: &SqlFileExecutionRecord,
    cmd_job: Option<&zql_store::SqlCommandJobRecord>,
) -> Value {
    let mut view = json!(ScriptTaskResponse::from_record(rec, cmd_job));
    let errors = parse_compilation_errors_value(rec.compilation_errors.as_deref());
    let additional = json!({
        "connectionId": rec.connection_id,
        "connectionName": rec.connection_name,
        "targetDbType": rec.target_db_type,
        "fileName": rec.file_name,
        "fileSize": rec.file_size,
        "checksumSha256": rec.checksum_sha256,
        "detectedCharset": rec.detected_charset,
        "processedBytes": rec.processed_bytes,
        "statementDelimiter": rec.statement_delimiter,
        "cancelRequested": rec.cancel_requested,
        "startedAt": rec.started_at,
        "createdAt": rec.created_at,
        "finishedAt": rec.finished_at,
        "compilationErrors": errors,
        "failedSqlPreview": rec.failed_sql.as_ref().map(|s| s.chars().take(500).collect::<String>()),
        "transaction": {
            "mode": rec.transaction_mode,
            "endOfFileAction": rec.end_of_file_action,
            "transactionControlCount": rec.transaction_control_count,
            "opaqueCount": rec.opaque_count,
            "commitCount": rec.commit_count,
            "rollbackCount": rec.rollback_count,
            "lastCommitIndex": rec.last_commit_index,
            "outcome": rec.transaction_outcome
        }
    });
    if let (Some(to), Value::Object(from)) = (view.as_object_mut(), additional) {
        to.extend(from);
    }
    view
}

pub(super) fn file_view_with_store(
    store: &zql_store::Store,
    rec: &SqlFileExecutionRecord,
) -> Value {
    let cmd = store.sql_command_job(rec.id).ok().flatten();
    file_view_with_job(rec, cmd.as_ref())
}

pub(super) fn file_view(rec: &SqlFileExecutionRecord) -> Value {
    file_view_with_job(rec, None)
}

pub(super) async fn persist_script(
    state: &ServerState,
    sql: &str,
) -> ZqlResult<std::path::PathBuf> {
    let dir = state.services.store.home().sql_files_dir();
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|_| ZqlError::internal(ApiMsg::CreateSqlDirFailed.text()))?;
    let path = dir.join(format!("script_{}.sql", Uuid::new_v4()));
    let mut opts = tokio::fs::OpenOptions::new();
    opts.create_new(true).write(true);
    #[cfg(unix)]
    opts.mode(0o600);
    let mut file = opts
        .open(&path)
        .await
        .map_err(|_| ZqlError::internal(ApiMsg::CreateSqlFileFailed.text()))?;
    if file.write_all(sql.as_bytes()).await.is_err() || file.sync_all().await.is_err() {
        let _ = tokio::fs::remove_file(&path).await;
        return Err(ZqlError::internal(ApiMsg::WriteSqlFileIncomplete.text()));
    }
    Ok(path)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Upload {
    connection_id: i64,
    file_name: Option<String>,
    delimiter: Option<String>,
    schema_name: Option<String>,
    table_name: Option<String>,
    #[serde(default)]
    conflict_mode: ImportConflictMode,
}

struct SqlFileScanSummary {
    charset: String,
    stmt_count: i64,
    required_perms: HashSet<ConnectionPermission>,
    worst_kind: StatementKind,
    unscoped_mutations: Vec<String>,
}

/// Inspect a SQL file on disk using `StreamingSqlFileReader` without loading the whole file into
/// RAM, collecting statement count, required RBAC permissions, and worst statement kind.
fn scan_sql_file_streaming(
    path: &std::path::Path,
    db_type: DbType,
    delimiter: Option<&str>,
) -> ZqlResult<SqlFileScanSummary> {
    let (mut reader, charset) = StreamingSqlFileReader::open(path, db_type, delimiter)?;
    let mut stmt_count: i64 = 0;
    let mut required_perms = HashSet::new();
    let mut worst_kind = StatementKind::Query;
    let mut unscoped_mutations = Vec::new();

    while let Some(stmt) = reader.next_statement()? {
        stmt_count += 1;
        let c = SqlClassifier::classify(&stmt.sql, db_type);
        required_permissions_for_classification(&c, &mut required_perms);
        match c.kind {
            StatementKind::Ddl => worst_kind = StatementKind::Ddl,
            StatementKind::Mutation => {
                if worst_kind != StatementKind::Ddl {
                    worst_kind = StatementKind::Mutation;
                }
            }
            StatementKind::Unknown => {
                if worst_kind == StatementKind::Query {
                    worst_kind = StatementKind::Unknown;
                }
            }
            StatementKind::Query => {
                if !c.readonly_safe && worst_kind == StatementKind::Query {
                    worst_kind = StatementKind::Unknown;
                }
            }
        }
        if c.is_unscoped_mutation && unscoped_mutations.len() < 20 {
            unscoped_mutations.push(stmt.sql.chars().take(500).collect());
        }
    }
    Ok(SqlFileScanSummary {
        charset,
        stmt_count,
        required_perms,
        worst_kind,
        unscoped_mutations,
    })
}

/// Stream-upload a SQL file directly to disk chunk-by-chunk (supports UTF-8 / UTF-8-BOM /
/// UTF-16LE / UTF-16BE) without buffering the full payload in memory.
pub(super) async fn upload_sql_file(
    State(s): State<ServerState>,
    h: HeaderMap,
    Query(q): Query<Upload>,
    body: Body,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let ctx = resolve_auth_context(&s, &h, true)?;
    let id = q.connection_id;
    let store = &s.services.store;
    ctx.require_permissions(store, id, &[Perm::Query])?;
    let profile = store.get_connection(id)?;
    let name = q.file_name.unwrap_or_else(|| "script.sql".into());
    if name.trim().is_empty()
        || name.len() > 255
        || name.contains(['/', '\\', '\0'])
        || q.delimiter
            .as_ref()
            .is_some_and(|d| d.len() > 16 || d.trim().is_empty())
    {
        return Err(ZqlError::bad_request(ApiMsg::InvalidFileNameOrDelimiter.text()).into());
    }

    let dir = store.home().sql_files_dir();
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|_| ZqlError::internal(ApiMsg::CreateSqlDirFailed.text()))?;
    let part_path = dir.join(format!(".upload_{}.part", Uuid::new_v4()));
    let final_path = dir.join(format!("script_{}.sql", Uuid::new_v4()));

    let mut open_opts = tokio::fs::OpenOptions::new();
    open_opts.create_new(true).write(true);
    #[cfg(unix)]
    open_opts.mode(0o600);
    let mut file = open_opts
        .open(&part_path)
        .await
        .map_err(|_| ZqlError::internal(ApiMsg::CreateSqlTempFileFailed.text()))?;

    let mut hasher = Sha256::new();
    let mut total_bytes: u64 = 0;
    let mut stream = body.into_data_stream();
    while let Some(chunk_res) = stream.next().await {
        let chunk = match chunk_res {
            Ok(c) => c,
            Err(e) => {
                drop(file);
                let _ = tokio::fs::remove_file(&part_path).await;
                return Err(ZqlError::bad_request(format_read_upload_stream_failed(e)).into());
            }
        };
        total_bytes = total_bytes.saturating_add(chunk.len() as u64);
        if total_bytes > MAX_STREAMING_SQL_UPLOAD_BYTES {
            drop(file);
            let _ = tokio::fs::remove_file(&part_path).await;
            return Err(ZqlError::bad_request(ApiMsg::SqlFileTooLarge512MiB.text()).into());
        }
        hasher.update(&chunk);
        if let Err(e) = file.write_all(&chunk).await {
            drop(file);
            let _ = tokio::fs::remove_file(&part_path).await;
            return Err(ZqlError::internal(format_write_sql_file_failed(e)).into());
        }
    }
    if let Err(e) = file.sync_all().await {
        drop(file);
        let _ = tokio::fs::remove_file(&part_path).await;
        return Err(ZqlError::internal(format_flush_sql_file_failed(e)).into());
    }
    drop(file);

    if total_bytes == 0 {
        let _ = tokio::fs::remove_file(&part_path).await;
        return Err(ZqlError::bad_request(ApiMsg::SqlFileEmpty.text()).into());
    }

    if let Err(e) = tokio::fs::rename(&part_path, &final_path).await {
        let _ = tokio::fs::remove_file(&part_path).await;
        return Err(ZqlError::internal(format_publish_sql_file_failed(e)).into());
    }

    let checksum = format!("{:x}", hasher.finalize());
    let scan_path = final_path.clone();
    let db_type = profile.db_type;
    let delim_owned = q.delimiter.clone();
    let req_locale = current_locale();
    let scan_res = tokio::task::spawn_blocking(move || {
        with_locale(req_locale, || {
            scan_sql_file_streaming(&scan_path, db_type, delim_owned.as_deref())
        })
    })
    .await
    .map_err(|_| ZqlError::internal(ApiMsg::ScanSqlFileTaskFailed.text()))?;

    let scan = match scan_res {
        Ok(v) => v,
        Err(err) => {
            let _ = tokio::fs::remove_file(&final_path).await;
            return Err(err.into());
        }
    };
    if scan.stmt_count == 0 {
        let _ = tokio::fs::remove_file(&final_path).await;
        return Err(ZqlError::bad_request(ApiMsg::NoExecutableStatements.text()).into());
    }
    if let Err(err) = ctx.require_permissions(
        store,
        id,
        &scan.required_perms.into_iter().collect::<Vec<_>>(),
    ) {
        let _ = tokio::fs::remove_file(&final_path).await;
        return Err(err.into());
    }

    let rec = store.create_sql_file_execution(&SqlFileExecutionRecord {
        connection_id: id,
        connection_name: profile.name,
        target_db_type: profile.db_type.code().into(),
        file_name: name,
        file_path: final_path.display().to_string(),
        file_size: total_bytes as i64,
        checksum_sha256: checksum,
        detected_charset: scan.charset,
        statement_delimiter: q.delimiter,
        transaction_mode: "AUTOCOMMIT".into(),
        end_of_file_action: "ROLLBACK".into(),
        status: "READY".into(),
        phase: Some("READY".into()),
        statement_total: scan.stmt_count,
        actor: ctx.actor,
        created_at: Utc::now().to_rfc3339(),
        ..Default::default()
    });
    let rec = match rec {
        Ok(r) => r,
        Err(e) => {
            let _ = tokio::fs::remove_file(&final_path).await;
            return Err(e.into());
        }
    };
    let uploaded_schema = q
        .schema_name
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(ToOwned::to_owned);
    if let Some(ref schema_ns) = uploaded_schema {
        let mut schemas = s
            .sql_file_schemas
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        schemas.insert(rec.id, schema_ns.clone());
    }
    let mut view = file_view(&rec);
    if let Some(obj) = view.as_object_mut() {
        obj.insert("schemaName".into(), json!(uploaded_schema));
    }
    Ok((StatusCode::ACCEPTED, Json(view)))
}

/// Upload CSV (`FORMAT == 1`) or XLSX (`FORMAT == 2`) import payload and generate target-dialect
/// SQL file ready for execution.
pub(super) async fn upload_import_file<const FORMAT: u8>(
    State(s): State<ServerState>,
    h: HeaderMap,
    Query(q): Query<Upload>,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let ctx = resolve_auth_context(&s, &h, true)?;
    let id = q.connection_id;
    let store = &s.services.store;
    ctx.require_permissions(store, id, &[Perm::Query, Perm::DataWrite])?;
    let profile = store.get_connection(id)?;
    let name = q
        .file_name
        .unwrap_or_else(|| ["script.sql", "import.csv", "import.xlsx"][FORMAT as usize].into());
    if name.trim().is_empty()
        || name.len() > 255
        || name.contains(['/', '\\', '\0'])
        || q.delimiter.is_some()
    {
        return Err(ZqlError::bad_request(ApiMsg::InvalidFileNameOrDelimiter.text()).into());
    }

    let req = ImportRequest {
        connection_id: id,
        schema_name: q.schema_name,
        table_name: q
            .table_name
            .filter(|v| !v.is_empty())
            .ok_or_else(|| ZqlError::bad_request(ApiMsg::ImportTargetTableRequired.text()))?,
        format: if FORMAT == 1 {
            ImportFormat::Csv
        } else {
            ImportFormat::Xlsx
        },
        conflict_mode: q.conflict_mode,
        payload: body.to_vec(),
        actor: Some(ctx.actor.clone()),
        production_confirmation: None,
    };
    let (sql, _) = s
        .services
        .engine
        .import
        .generate_import_script(&req)
        .await?;
    if sql.len() > 64 * 1024 * 1024 {
        return Err(ZqlError::bad_request(ApiMsg::SqlExceeds64MiB.text()).into());
    }
    authorize_sql(&s, &ctx, id, &sql, None)?;
    let spans = SqlSplitter::split(&sql, profile.db_type, None);
    if spans.is_empty() {
        return Err(ZqlError::bad_request(ApiMsg::NoExecutableStatements.text()).into());
    }
    let path = persist_script(&s, &sql).await?;
    let rec = store.create_sql_file_execution(&SqlFileExecutionRecord {
        connection_id: id,
        connection_name: profile.name,
        target_db_type: profile.db_type.code().into(),
        file_name: name,
        file_path: path.display().to_string(),
        file_size: sql.len() as i64,
        checksum_sha256: format!("{:x}", Sha256::digest(sql.as_bytes())),
        detected_charset: "UTF-8".into(),
        statement_delimiter: None,
        transaction_mode: "AUTOCOMMIT".into(),
        end_of_file_action: "ROLLBACK".into(),
        status: "READY".into(),
        phase: Some("READY".into()),
        statement_total: spans.len() as i64,
        actor: ctx.actor,
        created_at: Utc::now().to_rfc3339(),
        ..Default::default()
    });
    let rec = match rec {
        Ok(r) => r,
        Err(e) => {
            let _ = tokio::fs::remove_file(path).await;
            return Err(e.into());
        }
    };
    Ok((StatusCode::OK, Json(file_view(&rec))))
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Start {
    production_confirmation: Option<String>,
    transaction_mode: ScriptTransactionMode,
    end_of_file_action: ScriptEofAction,
    unscoped_mutation_confirmed: bool,
    schema_name: Option<String>,
}

struct ClaimGuard {
    set: Arc<std::sync::Mutex<HashSet<i64>>>,
    id: i64,
    armed: bool,
}

impl ClaimGuard {
    fn acquire(set: &Arc<std::sync::Mutex<HashSet<i64>>>, id: i64) -> ZqlResult<Self> {
        let mut guard = set.lock().unwrap_or_else(|e| e.into_inner());
        if !guard.insert(id) {
            return Err(ZqlError::conflict(
                ErrorCode::SqlFileNotReady,
                ApiMsg::TaskAlreadyStartingOrRunning.text(),
            ));
        }
        Ok(Self {
            set: set.clone(),
            id,
            armed: true,
        })
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for ClaimGuard {
    fn drop(&mut self) {
        if self.armed {
            let mut guard = self.set.lock().unwrap_or_else(|e| e.into_inner());
            guard.remove(&self.id);
        }
    }
}

pub(super) async fn start_file(
    State(s): State<ServerState>,
    h: HeaderMap,
    Path(id): Path<i64>,
    body: Option<Json<Start>>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let ctx = resolve_auth_context(&s, &h, true)?;
    ctx.require_authenticated()?;
    let req = body.map(|b| b.0).unwrap_or_default();
    let store = &s.services.store;
    let rec = store.get_sql_file_execution(id)?;
    check_file(&s, &ctx, &rec)?;
    if rec.status != "READY" || rec.actor != ctx.actor || rec.cancel_requested {
        return Err(ZqlError::conflict(ErrorCode::SqlFileNotReady, ApiMsg::TaskCannotStart.text()).into());
    }
    if req.transaction_mode == ScriptTransactionMode::Script {
        ctx.require_permissions(store, rec.connection_id, &[Perm::DataWrite])?;
    }

    // Atomic in-process claim prevents concurrent double-start races before spawning `execute_existing`
    let mut claim_guard = ClaimGuard::acquire(&s.claiming_sql_files, id)?;

    // Re-read after acquiring claim guard to confirm still READY
    let rec = store.get_sql_file_execution(id)?;
    if rec.status != "READY" || rec.cancel_requested {
        return Err(ZqlError::conflict(ErrorCode::SqlFileNotReady, ApiMsg::TaskCannotStart.text()).into());
    }

    let path = std::path::Path::new(&rec.file_path).to_path_buf();
    let meta = tokio::fs::symlink_metadata(&path)
        .await
        .map_err(|_| ZqlError::bad_request(ApiMsg::SqlFileNotFound.text()))?;
    if !meta.is_file()
        || meta.len() > MAX_STREAMING_SQL_UPLOAD_BYTES
        || path.parent() != Some(store.home().sql_files_dir().as_path())
    {
        return Err(ZqlError::bad_request(ApiMsg::SqlFilePathOrSizeInvalid.text()).into());
    }

    let profile = store.get_connection(rec.connection_id)?;
    let path_for_verify = path.clone();
    let delim_for_verify = rec.statement_delimiter.clone();
    let db_type = profile.db_type;
    let req_locale = current_locale();
    let (checksum, scan) =
        tokio::task::spawn_blocking(move || -> ZqlResult<(String, SqlFileScanSummary)> {
            with_locale(req_locale, || {
                let (csum, _) = compute_file_checksum_and_charset(&path_for_verify)?;
                let summary = scan_sql_file_streaming(
                    &path_for_verify,
                    db_type,
                    delim_for_verify.as_deref(),
                )?;
                Ok((csum, summary))
            })
        })
        .await
        .map_err(|_| ZqlError::internal(ApiMsg::VerifySqlFileTaskFailed.text()))??;

    if !checksum.eq_ignore_ascii_case(&rec.checksum_sha256) {
        return Err(ZqlError::bad_request(ApiMsg::SqlFileChangedReupload.text()).into());
    }
    if scan.stmt_count == 0 {
        return Err(ZqlError::bad_request(ApiMsg::NoExecutableStatements.text()).into());
    }

    ctx.require_permissions(
        store,
        rec.connection_id,
        &scan.required_perms.into_iter().collect::<Vec<_>>(),
    )?;

    let prod_confirm = req
        .production_confirmation
        .or_else(|| extract_production_confirmation(&h));
    ExecutionGuard::check_execution(
        &profile,
        scan.worst_kind,
        prod_confirm.as_deref(),
        &scan.unscoped_mutations,
        req.unscoped_mutation_confirmed,
    )?;

    // Persist requested transaction_mode & end_of_file_action on the READY row before `execute_existing` claims it
    let tx_mode_str = format!("{:?}", req.transaction_mode).to_ascii_uppercase();
    let eof_str = format!("{:?}", req.end_of_file_action).to_ascii_uppercase();
    store.with_conn(|conn| {
        let updated = conn
            .execute(
                "UPDATE sql_file_execution SET transaction_mode = ?1, end_of_file_action = ?2 WHERE id = ?3 AND status = 'READY'",
                (&tx_mode_str, &eof_str, id),
            )
            .map_err(|e| ZqlError::internal(format_update_sql_file_mode_failed(e)))?;
        if updated != 1 {
            return Err(ZqlError::conflict(
                ErrorCode::SqlFileNotReady,
                ApiMsg::TaskCannotStart.text(),
            ));
        }
        Ok(())
    })?;

    if store.sql_command_job(id)?.is_none() {
        store.create_sql_command_job(id, "STOP")?;
    }

    {
        let mut fin = s.finalizing_sql_files.lock().unwrap_or_else(|e| e.into_inner());
        fin.insert(id);
    }

    // Disarm sync drop guard; ownership moves to background task
    claim_guard.disarm();
    let mut preview = rec.clone();
    preview.status = "RUNNING".into();
    preview.phase = Some("EXECUTING".into());
    preview.transaction_mode = tx_mode_str;
    preview.end_of_file_action = eof_str;
    preview.started_at = Some(Utc::now().to_rfc3339());

    let effective_schema = req
        .schema_name
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| {
            s.sql_file_schemas
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&id)
                .cloned()
        });

    let state_bg = s.clone();
    let actor = ctx.actor.clone();
    let unscoped_confirmed = req.unscoped_mutation_confirmed;
    let file_path_bg = path;
    let delim_bg = rec.statement_delimiter.clone();
    let tx_mode_bg = req.transaction_mode;
    let eof_action_bg = req.end_of_file_action;
    let schema_bg = effective_schema.clone();

    tokio::spawn(with_locale_async(req_locale, async move {
        let result = if let Some(schema_ns) = schema_bg.as_deref() {
            execute_claimed_file_with_schema(
                &state_bg,
                id,
                schema_ns,
                tx_mode_bg,
                eof_action_bg,
                prod_confirm.as_deref(),
                unscoped_confirmed,
                &actor,
            )
            .await
        } else {
            state_bg
                .services
                .ops
                .sql_file
                .execute_existing(id, prod_confirm.as_deref(), unscoped_confirmed, Some(&actor))
                .await
        };

        // Populate per-statement `sql_command_log` entries via streaming reader so command-log API
        // remains consistent with streaming execution without buffering the SQL file in memory.
        let final_rec = match result {
            Ok(done_rec) => Some(done_rec),
            Err(err) => {
                let _ = state_bg.services.store.append_sql_command_log(
                    id,
                    "ERROR",
                    Some(1),
                    None,
                    None,
                    None,
                    &err.message,
                );
                state_bg.services.store.get_sql_file_execution(id).ok()
            }
        };

        if let Some(done_rec) = final_rec {
            let store_sync = state_bg.services.store.clone();
            let _ = tokio::task::spawn_blocking(move || {
                with_locale(req_locale, || {
                    sync_command_logs_for_streamed_file(
                        &store_sync,
                        &done_rec,
                        &file_path_bg,
                        db_type,
                        delim_bg.as_deref(),
                    );
                });
            })
            .await;
        }

        {
            let mut schemas = state_bg
                .sql_file_schemas
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            schemas.remove(&id);
        }
        {
            let mut fin = state_bg
                .finalizing_sql_files
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            fin.remove(&id);
        }
        {
            let mut claiming = state_bg
                .claiming_sql_files
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            claiming.remove(&id);
        }
    }));

    let mut preview_val = file_view(&preview);
    if let Some(obj) = preview_val.as_object_mut() {
        obj.insert("schemaName".into(), json!(effective_schema));
    }
    Ok((StatusCode::ACCEPTED, Json(preview_val)))
}

#[allow(clippy::too_many_arguments)]
async fn execute_claimed_file_with_schema(
    state: &ServerState,
    execution_id: i64,
    schema_name: &str,
    tx_mode: ScriptTransactionMode,
    eof_action: ScriptEofAction,
    production_confirmation: Option<&str>,
    unscoped_confirmed: bool,
    actor: &str,
) -> ZqlResult<SqlFileExecutionRecord> {
    let store = &state.services.store;
    let mut rec = store.get_sql_file_execution(execution_id)?;
    let profile = store.get_connection(rec.connection_id)?;
    ExecutionGuard::check_execution(
        &profile,
        StatementKind::Ddl,
        production_confirmation,
        &[],
        true,
    )?;

    let path = std::path::PathBuf::from(&rec.file_path);
    let file_size = std::fs::metadata(&path)
        .map_err(|_| ZqlError::bad_request(ApiMsg::SqlFileNotFound.text()))?
        .len() as i64;

    rec.started_at = Some(Utc::now().to_rfc3339());
    rec.status = "RUNNING".into();
    rec.phase = Some("EXECUTING".into());
    store.claim_sql_file_execution(&rec)?;

    let op_id = format!("sqlfile:{}", rec.id);
    let op_guard = match state
        .services
        .ops
        .coordinator
        .register_guarded(
            &op_id,
            OperationKind::SqlFile,
            Some(profile.id),
            &rec.file_name,
            file_size.max(1) as u64,
        )
        .await
    {
        Ok(g) => g,
        Err(err) => {
            rec.status = "FAILED".into();
            rec.phase = Some("FINISHED".into());
            rec.finished_at = Some(Utc::now().to_rfc3339());
            rec.message = Some(err.message.clone());
            let _ = store.update_sql_file_execution_checked(&rec);
            return Err(err);
        }
    };
    let cancel = op_guard.cancel_token();
    let dialect = state
        .services
        .engine
        .dialects
        .dialect_for(profile.db_type, &profile.jdbc_url);
    let use_tx = tx_mode == ScriptTransactionMode::Script;

    let setup_res: ZqlResult<(_, _, StreamingSqlFileReader)> = async {
        let (session, tunnel) = state.services.engine.pools.open_dedicated(profile.id).await?;
        state.services.engine.pools.ensure_current(&profile)?;
        session.activate_namespace(schema_name).await?;
        if use_tx {
            session.begin_transaction().await?;
        }
        let (stream_reader, _) = StreamingSqlFileReader::open(
            &path,
            profile.db_type,
            rec.statement_delimiter.as_deref(),
        )?;
        Ok((session, tunnel, stream_reader))
    }
    .await;

    let (session, _tunnel, mut stream_reader) = match setup_res {
        Ok(v) => v,
        Err(err) => {
            rec.status = "FAILED".into();
            rec.phase = Some("FINISHED".into());
            rec.finished_at = Some(Utc::now().to_rfc3339());
            rec.message = Some(err.message.clone());
            let _ = store.update_sql_file_execution_checked(&rec);
            op_guard.finish();
            return Err(err);
        }
    };

    let mut processed_bytes: i64 = 0;
    let mut stmt_done: i64 = 0;
    let mut failed = false;
    let mut logged_count: i64 = 0;
    let mut failed_count: i64 = 0;
    let mut first_failed_index: Option<i64> = None;
    let mut compile_errors_by_object: std::collections::BTreeMap<
        (String, String, String),
        Vec<zql_core::CompilationError>,
    > = std::collections::BTreeMap::new();

    loop {
        let next_stmt = match stream_reader.next_statement() {
            Ok(opt) => opt,
            Err(err) => {
                failed = true;
                rec.message = Some(err.message);
                break;
            }
        };
        let Some(stmt) = next_stmt else {
            break;
        };
        if cancel.is_cancelled() {
            rec.cancel_requested = true;
            break;
        }
        processed_bytes = stmt.processed_bytes;

        if use_tx
            && let Err(err) = zql_engine::validate_managed_statement(&stmt.sql, profile.db_type)
        {
            failed = true;
            failed_count += 1;
            first_failed_index.get_or_insert(stmt_done + 1);
            rec.failed_start_line = Some(stmt.start_line);
            rec.failed_end_line = Some(stmt.end_line);
            rec.failed_sql = Some(stmt.sql.chars().take(2000).collect());
            rec.message = Some(err.message.clone());
            let _ = store.append_sql_command_log(
                rec.id,
                "ERROR",
                Some(stmt_done + 1),
                Some(stmt.start_line),
                Some(stmt.end_line),
                None,
                &err.message,
            );
            logged_count += 1;
            break;
        }

        let classified = SqlClassifier::classify(&stmt.sql, profile.db_type);
        let unscoped_offender = if !unscoped_confirmed {
            if classified.is_unscoped_mutation {
                Some(stmt.sql.clone())
            } else if profile.db_type == DbType::SqlServer {
                SqlSplitter::split(&stmt.sql, profile.db_type, Some(";"))
                    .into_iter()
                    .find(|sub| SqlClassifier::classify(&sub.sql, profile.db_type).is_unscoped_mutation)
                    .map(|sub| sub.sql)
            } else {
                None
            }
        } else {
            None
        };
        if let Some(offending_sql) = unscoped_offender {
            let err =
                ExecutionGuard::check_unscoped_mutations(std::slice::from_ref(&offending_sql), false)
                    .err()
                    .unwrap_or_else(|| ZqlError::bad_request(ApiMsg::ExecutionFailed.text()));
            failed = true;
            failed_count += 1;
            first_failed_index.get_or_insert(stmt_done + 1);
            rec.failed_start_line = Some(stmt.start_line);
            rec.failed_end_line = Some(stmt.end_line);
            rec.failed_sql = Some(stmt.sql.chars().take(2000).collect());
            rec.message = Some(err.message.clone());
            let _ = store.append_sql_command_log(
                rec.id,
                "ERROR",
                Some(stmt_done + 1),
                Some(stmt.start_line),
                Some(stmt.end_line),
                None,
                &err.message,
            );
            logged_count += 1;
            break;
        }
        let is_tx_ctrl = classified.detailed_kind == DetailedStatementKind::TransactionControl;
        if is_tx_ctrl {
            rec.transaction_control_count += 1;
        }
        if classified.detailed_kind == DetailedStatementKind::Other {
            rec.opaque_count += 1;
        }

        let started = std::time::Instant::now();
        let exec_res = if statement_returns_rows(&stmt.sql, profile.db_type) {
            session
                .execute_query(&stmt.sql, &[], 500, 300, cancel.clone())
                .await
                .map(|_| ())
        } else {
            session
                .execute_update(&stmt.sql, &[], 300, cancel.clone())
                .await
                .map(|_| ())
        };
        let elapsed_ms = started.elapsed().as_millis() as i64;
        if cancel.is_cancelled() {
            rec.cancel_requested = true;
            break;
        }
        match exec_res {
            Ok(()) => {
                stmt_done += 1;
                let _ = store.append_sql_command_log(
                    rec.id,
                    "SUCCESS",
                    Some(stmt_done),
                    Some(stmt.start_line),
                    Some(stmt.end_line),
                    Some(elapsed_ms),
                    ApiMsg::ExecutionSucceeded.text(),
                );
                logged_count += 1;
                if is_tx_ctrl && !use_tx {
                    let lead = leading_sql_keyword(&stmt.sql);
                    if lead == "COMMIT" {
                        rec.commit_count += 1;
                        rec.last_commit_index = Some(stmt_done);
                    } else if lead == "ROLLBACK" && !is_rollback_to_savepoint(&stmt.sql) {
                        rec.rollback_count += 1;
                    }
                }
                if let Some(err_sql) = dialect.compilation_errors_sql()
                    && classified.kind == StatementKind::Ddl
                    && let Some((key, errs)) = collect_oracle_compilation_errors(
                        &session,
                        err_sql,
                        &stmt.sql,
                        profile.db_type,
                    )
                    .await
                {
                    apply_compilation_errors_snapshot(&mut compile_errors_by_object, key, errs);
                }
            }
            Err(err) => {
                failed = true;
                failed_count += 1;
                first_failed_index.get_or_insert(stmt_done + 1);
                rec.failed_start_line = Some(stmt.start_line);
                rec.failed_end_line = Some(stmt.end_line);
                rec.failed_sql = Some(stmt.sql.chars().take(2000).collect());
                rec.message = Some(err.message.clone());
                let _ = store.append_sql_command_log(
                    rec.id,
                    "ERROR",
                    Some(stmt_done + 1),
                    Some(stmt.start_line),
                    Some(stmt.end_line),
                    Some(elapsed_ms),
                    &err.message,
                );
                logged_count += 1;
                break;
            }
        }
        op_guard
            .update_progress(
                Some("EXECUTING"),
                processed_bytes.max(0) as u64,
                Some(file_size.max(1) as u64),
            )
            .await;
    }

    let mut commit_unknown = false;
    if use_tx {
        if failed
            || cancel.is_cancelled()
            || rec.cancel_requested
            || eof_action == ScriptEofAction::Rollback
        {
            if let Err(err) = zql_ops::sql_file::rollback_script(session.as_ref(), &mut rec).await {
                failed = true;
                rec.message = Some(err.message);
            }
        } else {
            // Atomic commit handoff aligned with `restore.rs::finalize_restore_transaction`:
            // transition `phase` to `COMMITTING` only when no cancellation has been persisted.
            let entered_committing = store
                .with_conn(|conn| {
                    let affected = conn
                        .execute(
                            "UPDATE sql_file_execution SET phase = 'COMMITTING' \
                             WHERE id = ?1 AND status = 'RUNNING' AND cancel_requested = 0",
                            [rec.id],
                        )
                        .map_err(|e| ZqlError::internal(e.to_string()))?;
                    Ok(affected == 1)
                })
                .unwrap_or(false);

            if !entered_committing || cancel.is_cancelled() {
                rec.cancel_requested = true;
                if let Err(err) =
                    zql_ops::sql_file::rollback_script(session.as_ref(), &mut rec).await
                {
                    failed = true;
                    rec.message = Some(err.message);
                }
            } else {
                rec.phase = Some("COMMITTING".into());
                op_guard
                    .update_progress(
                        Some("COMMITTING"),
                        processed_bytes.max(0) as u64,
                        Some(file_size.max(1) as u64),
                    )
                    .await;
                match session.commit_transaction().await {
                    Ok(()) => {
                        rec.commit_count += 1;
                        rec.last_commit_index = Some(stmt_done);
                        rec.transaction_outcome = Some("COMMITTED".into());
                    }
                    Err(err) => {
                        commit_unknown = true;
                        rec.message = Some(err.message);
                        rec.transaction_outcome = Some("COMMIT_UNKNOWN".into());
                    }
                }
            }
        }
    }

    let collected_compile_errors: Vec<zql_core::CompilationError> =
        compile_errors_by_object.into_values().flatten().collect();
    rec.compilation_errors = if collected_compile_errors.is_empty() {
        None
    } else {
        serde_json::to_string(&collected_compile_errors).ok()
    };
    rec.processed_bytes = processed_bytes.min(file_size);
    rec.statement_total = rec.statement_total.max(stmt_done + failed_count);
    rec.statement_done = stmt_done;
    rec.status = if rec.transaction_outcome.as_deref() == Some("COMMITTED") {
        rec.cancel_requested = rec.cancel_requested || cancel.is_cancelled();
        "SUCCESS".into()
    } else if commit_unknown || rec.transaction_outcome.as_deref() == Some("COMMIT_UNKNOWN") {
        rec.cancel_requested = rec.cancel_requested || cancel.is_cancelled();
        "UNKNOWN".into()
    } else if (cancel.is_cancelled() || rec.cancel_requested)
        && !matches!(
            rec.transaction_outcome.as_deref(),
            Some("ROLLBACK_FAILED" | "COMMIT_FAILED" | "COMMIT_UNKNOWN")
        )
    {
        rec.cancel_requested = true;
        "CANCELLED".into()
    } else if failed {
        "FAILED".into()
    } else {
        "SUCCESS".into()
    };
    rec.phase = Some(if rec.status == "UNKNOWN" {
        "UNKNOWN".into()
    } else if rec.status == "CANCELLED" {
        "CANCELLED".into()
    } else {
        "FINISHED".into()
    });
    rec.finished_at = Some(Utc::now().to_rfc3339());
    let _ = store.with_conn(|conn| {
        conn.execute(
            "UPDATE sql_command_job SET failed_count = ?1, first_failed_index = COALESCE(?2, first_failed_index), log_count = MAX(log_count, ?3) WHERE job_id = ?4",
            (failed_count, first_failed_index, logged_count, rec.id),
        )
        .map_err(|e| ZqlError::internal(e.to_string()))?;
        Ok(())
    });
    let _ = store.update_sql_file_execution_checked(&rec);
    let audit_action = match rec.status.as_str() {
        "SUCCESS" => "SQL_FILE_SUCCESS",
        "CANCELLED" => "SQL_FILE_CANCELLED",
        _ => "SQL_FILE_FAILED",
    };
    let audit_detail = if let Some(ref outcome) = rec.transaction_outcome {
        format!("schema={}, status={}, outcome={}", schema_name, rec.status, outcome)
    } else {
        format!("schema={}, status={}", schema_name, rec.status)
    };
    let _ = crate::security::append_audit_with_context(
        store,
        zql_store::NewAuditEvent {
            actor: actor.into(),
            action: audit_action.into(),
            connection_id: Some(profile.id),
            target: Some(format!("connection:{} file:{}", profile.id, rec.file_name)),
            detail: Some(audit_detail),
            ..Default::default()
        },
    );
    state
        .services
        .engine
        .metadata
        .invalidate_connection(profile.id)
        .await;
    op_guard.finish();
    Ok(rec)
}

fn sync_command_logs_for_streamed_file(
    store: &zql_store::Store,
    done_rec: &SqlFileExecutionRecord,
    path: &std::path::Path,
    db_type: DbType,
    delimiter: Option<&str>,
) {
    let existing = store
        .list_sql_command_logs(done_rec.id, 0, 1)
        .unwrap_or_default();
    if !existing.is_empty() {
        return;
    }
    let Ok((mut reader, _)) = StreamingSqlFileReader::open(path, db_type, delimiter) else {
        return;
    };
    let succeeded = done_rec.statement_done.max(0);
    let mut idx: i64 = 0;
    let mut logged: i64 = 0;
    let mut failed_count: i64 = 0;
    let mut first_failed: Option<i64> = None;

    while let Ok(Some(stmt)) = reader.next_statement() {
        idx += 1;
        if idx <= succeeded {
            let _ = store.append_sql_command_log(
                done_rec.id,
                "SUCCESS",
                Some(idx),
                Some(stmt.start_line),
                Some(stmt.end_line),
                None,
                ApiMsg::ExecutionSucceeded.text(),
            );
            logged += 1;
        } else if done_rec.status == "FAILED" {
            failed_count = 1;
            first_failed = Some(idx);
            let _ = store.append_sql_command_log(
                done_rec.id,
                "ERROR",
                Some(idx),
                Some(stmt.start_line),
                Some(stmt.end_line),
                None,
                done_rec
                    .message
                    .as_deref()
                    .unwrap_or_else(|| ApiMsg::ExecutionFailed.text()),
            );
            logged += 1;
            break;
        } else {
            break;
        }
    }

    let _ = store.with_conn(|conn| {
        conn.execute(
            "UPDATE sql_command_job SET failed_count = ?1, first_failed_index = COALESCE(?2, first_failed_index), log_count = MAX(log_count, ?3) WHERE job_id = ?4",
            (failed_count, first_failed, logged, done_rec.id),
        )
        .map_err(|e| ZqlError::internal(e.to_string()))?;
        Ok(())
    });
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CommandWindowBody {
    connection_id: i64,
    #[serde(alias = "sql")]
    script: String,
    delimiter: Option<String>,
    on_error: Option<String>,
    production_confirmation: Option<String>,
    #[serde(default)]
    unscoped_mutation_confirmed: bool,
}

/// `POST /api/sql-file-executions/commands` — submit a Command Window job.
pub(super) async fn post_command_window(
    State(s): State<ServerState>,
    h: HeaderMap,
    Json(req): Json<CommandWindowBody>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&s, &h, true)?;
    authorize_sql(&s, &ctx, req.connection_id, &req.script, req.delimiter.as_deref())?;
    let prod_confirm = req
        .production_confirmation
        .or_else(|| extract_production_confirmation(&h));
    let on_error = req.on_error.unwrap_or_else(|| "STOP".into());
    let view = s
        .services
        .ops
        .sql_file
        .run_command_window(&CommandWindowRequest {
            connection_id: req.connection_id,
            script: req.script,
            delimiter: req.delimiter,
            on_error,
            production_confirmation: prod_confirm,
            unscoped_mutation_confirmed: req.unscoped_mutation_confirmed,
            actor: Some(ctx.actor),
        })
        .await?;
    Ok(Json(json!({
        "id": view.execution.id,
        "status": view.execution.status,
        "job": file_view_with_job(&view.execution, Some(&view.job)),
        "command": view.job,
        "entries": view.logs,
    })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct FileQuery {
    connection_id: Option<i64>,
    page: Option<usize>,
    page_size: Option<usize>,
    after: Option<i64>,
    limit: Option<usize>,
}

pub(super) async fn list_files(
    State(s): State<ServerState>,
    h: HeaderMap,
    Query(q): Query<FileQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&s, &h, false)?;
    ctx.require_authenticated()?;
    let store = &s.services.store;
    if let Some(id) = q.connection_id {
        ctx.require_permissions(store, id, &[Perm::Query])?;
    }
    let page = q.page.unwrap_or(0);
    let size = q.page_size.unwrap_or(20).clamp(1, 200);
    let mut items: Vec<_> = store
        .list_sql_file_executions(q.connection_id, 10000)?
        .iter()
        .filter(|r| can_access_file(&s, &ctx, r))
        .skip(page.saturating_mul(size))
        .take(size + 1)
        .map(|r| file_view_with_store(store, r))
        .collect();
    let more = items.len() > size;
    items.truncate(size);
    Ok(Json(
        json!({"items":items,"page":page,"pageSize":size,"hasMore":more}),
    ))
}

pub(super) async fn command_log(
    State(s): State<ServerState>,
    h: HeaderMap,
    Path(id): Path<i64>,
    Query(q): Query<FileQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&s, &h, false)?;
    ctx.require_authenticated()?;
    let store = &s.services.store;
    let mut rec = store.get_sql_file_execution(id)?;
    check_file(&s, &ctx, &rec)?;
    // If post-`execute_existing` log synchronization is still finishing (<1ms), keep status RUNNING
    // so polling callers never observe terminal status before command-log entries are committed.
    let finalizing = s
        .finalizing_sql_files
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(&id);
    if finalizing {
        rec.status = "RUNNING".into();
        rec.phase = Some("EXECUTING".into());
    }
    let size = q.limit.unwrap_or(500).clamp(1, 1000);
    let mut entries = store.list_sql_command_logs(id, q.after.unwrap_or(0).max(0), size + 1)?;
    let more = entries.len() > size;
    entries.truncate(size);
    let cmd_job = store.sql_command_job(id)?;
    Ok(Json(json!({
        "job": file_view_with_job(&rec, cmd_job.as_ref()),
        "command": cmd_job,
        "entries": entries,
        "hasMore": more
    })))
}
