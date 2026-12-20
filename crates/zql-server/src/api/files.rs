use super::*;
use crate::auth::AuthContext;
use axum::body::Bytes;
use zql_core::{ImportConflictMode, ZqlResult};
use zql_engine::{ImportFormat, ImportRequest};

pub(super) fn check_file(
    state: &ServerState,
    ctx: &AuthContext,
    rec: &SqlFileExecutionRecord,
) -> ZqlResult<()> {
    ctx.require_authenticated()?;
    if rec.actor != ctx.actor && ctx.require_admin().is_err() {
        return Err(ZqlError::forbidden(
            ErrorCode::AccessDenied,
            "无权查看或操作他人的任务。",
        ));
    }
    ctx.require_permissions(&state.services.store, rec.connection_id, &[Perm::Query])
}
pub(super) fn file_view(rec: &SqlFileExecutionRecord) -> Value {
    let mut view = json!(ScriptTaskResponse::from(rec));
    let errors = rec
        .compilation_errors
        .as_deref()
        .map(|s| s.lines().collect::<Vec<_>>())
        .unwrap_or_default();
    let additional = json!({"connectionId":rec.connection_id,"connectionName":rec.connection_name,"targetDbType":rec.target_db_type,
        "fileName":rec.file_name,"fileSize":rec.file_size,"checksumSha256":rec.checksum_sha256,"detectedCharset":rec.detected_charset,
        "processedBytes":rec.processed_bytes,"statementDelimiter":rec.statement_delimiter,"cancelRequested":rec.cancel_requested,
        "startedAt":rec.started_at,"createdAt":rec.created_at,"finishedAt":rec.finished_at,"compilationErrors":errors,
        "failedSqlPreview":rec.failed_sql.as_ref().map(|s|s.chars().take(500).collect::<String>()),
        "transaction":{"mode":rec.transaction_mode,"endOfFileAction":rec.end_of_file_action,"commitCount":rec.commit_count,"rollbackCount":rec.rollback_count,"outcome":rec.transaction_outcome}});
    if let (Some(to), Value::Object(from)) = (view.as_object_mut(), additional) {
        to.extend(from);
    }
    view
}
pub(super) async fn persist_script(
    state: &ServerState,
    sql: &str,
) -> ZqlResult<std::path::PathBuf> {
    use tokio::io::AsyncWriteExt;
    let dir = state.services.store.home().sql_files_dir();
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|_| ZqlError::internal("无法创建 SQL 文件目录。"))?;
    let path = dir.join(format!("script_{}.sql", Uuid::new_v4()));
    let mut opts = tokio::fs::OpenOptions::new();
    opts.create_new(true).write(true);
    #[cfg(unix)]
    opts.mode(0o600);
    let mut file = opts
        .open(&path)
        .await
        .map_err(|_| ZqlError::internal("无法创建 SQL 文件。"))?;
    if file.write_all(sql.as_bytes()).await.is_err() || file.sync_all().await.is_err() {
        let _ = tokio::fs::remove_file(&path).await;
        return Err(ZqlError::internal("无法完整写入 SQL 文件。"));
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
pub(super) async fn upload_file<const FORMAT: u8>(
    State(s): State<ServerState>,
    h: HeaderMap,
    Query(q): Query<Upload>,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let ctx = resolve_auth_context(&s, &h, true)?;
    let id = q.connection_id;
    let store = &s.services.store;
    ctx.require_permissions(store, id, &[Perm::Query])?;
    let profile = store.get_connection(id)?;
    let name = q
        .file_name
        .unwrap_or_else(|| ["script.sql", "import.csv", "import.xlsx"][FORMAT as usize].into());
    if name.trim().is_empty()
        || name.len() > 255
        || name.contains(['/', '\\', '\0'])
        || q.delimiter
            .as_ref()
            .is_some_and(|d| d.len() > 16 || d.trim().is_empty() || FORMAT != 0)
    {
        return Err(ZqlError::bad_request("文件名或分隔符不合法。").into());
    }
    let sql = if FORMAT == 0 {
        String::from_utf8(body.to_vec())
            .map_err(|_| ZqlError::bad_request("请上传 UTF-8 SQL 文件。"))?
    } else {
        ctx.require_permissions(store, id, &[Perm::DataWrite])?;
        let req = ImportRequest {
            connection_id: id,
            schema_name: q.schema_name,
            table_name: q
                .table_name
                .filter(|v| !v.is_empty())
                .ok_or_else(|| ZqlError::bad_request("请指定导入目标表。"))?,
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
        let (stmts, _) = s
            .services
            .engine
            .import
            .generate_import_statements(&req)
            .await?;
        stmts.join(";\n")
    };
    if sql.len() > 64 * 1024 * 1024 {
        return Err(ZqlError::bad_request("SQL 超过 64 MiB。").into());
    }
    authorize_sql(&s, &ctx, id, &sql, q.delimiter.as_deref())?;
    let spans = SqlSplitter::split(&sql, profile.db_type, q.delimiter.as_deref());
    if spans.is_empty() {
        return Err(ZqlError::bad_request("文件中没有可执行的语句。").into());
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
        statement_delimiter: q.delimiter,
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
    Ok((
        if FORMAT == 0 {
            StatusCode::ACCEPTED
        } else {
            StatusCode::OK
        },
        Json(file_view(&rec)),
    ))
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Start {
    production_confirmation: Option<String>,
    transaction_mode: ScriptTransactionMode,
    end_of_file_action: ScriptEofAction,
    unscoped_mutation_confirmed: bool,
}
pub(super) async fn start_file(
    State(s): State<ServerState>,
    h: HeaderMap,
    Path(id): Path<i64>,
    body: Option<Json<Start>>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let ctx = resolve_auth_context(&s, &h, true)?;
    let req = body.map(|b| b.0).unwrap_or_default();
    let store = &s.services.store;
    let rec = store.get_sql_file_execution(id)?;
    check_file(&s, &ctx, &rec)?;
    if rec.status != "READY" || rec.actor != ctx.actor || rec.cancel_requested {
        return Err(ZqlError::conflict(ErrorCode::SqlFileNotReady, "该任务不能启动。").into());
    }
    if req.transaction_mode == ScriptTransactionMode::Script {
        ctx.require_permissions(store, rec.connection_id, &[Perm::DataWrite])?;
    }
    let path = std::path::Path::new(&rec.file_path);
    let meta = tokio::fs::symlink_metadata(path)
        .await
        .map_err(|_| ZqlError::bad_request("SQL 文件不存在。"))?;
    if !meta.is_file()
        || meta.len() > 64 * 1024 * 1024
        || path.parent() != Some(store.home().sql_files_dir().as_path())
    {
        return Err(ZqlError::bad_request("SQL 文件路径或大小异常。").into());
    }
    let sql = tokio::fs::read_to_string(path)
        .await
        .map_err(|_| ZqlError::bad_request("无法读取 SQL 文件。"))?;
    if format!("{:x}", Sha256::digest(sql.as_bytes())) != rec.checksum_sha256 {
        return Err(ZqlError::bad_request("SQL 文件已变化，请重新上传。").into());
    }
    authorize_sql(
        &s,
        &ctx,
        rec.connection_id,
        &sql,
        rec.statement_delimiter.as_deref(),
    )?;
    let rec = run_script(
        &s,
        BackgroundScriptSpec {
            connection_id: rec.connection_id,
            sql,
            delimiter: rec.statement_delimiter.clone(),
            tx_mode: req.transaction_mode,
            eof_action: req.end_of_file_action,
            on_error: "STOP".into(),
            prod_confirm: req
                .production_confirmation
                .or_else(|| extract_production_confirmation(&h)),
            unscoped_confirmed: req.unscoped_mutation_confirmed,
            actor: ctx.actor,
            owner_agent_id: None,
        },
        Some(rec),
    )
    .await?;
    Ok((StatusCode::ACCEPTED, Json(file_view(&rec))))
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
        .filter(|r| check_file(&s, &ctx, r).is_ok())
        .skip(page.saturating_mul(size))
        .take(size + 1)
        .map(file_view)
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
    let store = &s.services.store;
    let rec = store.get_sql_file_execution(id)?;
    check_file(&s, &ctx, &rec)?;
    let size = q.limit.unwrap_or(500).clamp(1, 1000);
    let mut entries = store.list_sql_command_logs(id, q.after.unwrap_or(0).max(0), size + 1)?;
    let more = entries.len() > size;
    entries.truncate(size);
    Ok(Json(
        json!({"job":file_view(&rec),"command":store.sql_command_job(id)?,"entries":entries,"hasMore":more}),
    ))
}
