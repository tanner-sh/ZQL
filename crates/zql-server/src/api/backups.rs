use super::*;
use crate::auth::AuthContext;
use zql_store::BackupHistoryRecord;
pub(super) async fn get_backup_tasks(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(query): Query<BackupTaskQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    if let Some(connection_id) = query.connection_id {
        ctx.require_permissions(&state.services.store, connection_id, &[Perm::BackupRestore])?;
    }
    let tasks = state.services.ops.backup.list_tasks(query.connection_id)?;
    let tasks: Vec<_> = tasks
        .into_iter()
        .filter(|task| {
            ctx.has_permissions(
                &state.services.store,
                task.connection_id,
                &[Perm::BackupRestore],
            )
        })
        .collect();
    Ok(Json(
        serde_json::to_value(tasks).unwrap_or_else(|_| json!([])),
    ))
}

pub(super) async fn post_backup_cron_preview(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(request): Json<BackupCronPreviewRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_authenticated()?;
    let response = state.services.ops.backup.preview_cron(
        &request.cron,
        request.schedule_zone.as_deref(),
        request.count.unwrap_or(5),
    )?;
    Ok(Json(
        serde_json::to_value(response).unwrap_or_else(|_| json!({})),
    ))
}

pub(super) async fn delete_backup_task(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    check_task(&state, &ctx, id, true)?;
    ensure_idle(&state, id)?;
    state.services.ops.backup.delete_task(id, &ctx.actor)?;
    Ok(StatusCode::NO_CONTENT)
}

fn ensure_idle(state: &ServerState, id: i64) -> ApiResult<()> {
    if state
        .services
        .store
        .get_backup_task(id)?
        .last_status
        .as_deref()
        == Some("RUNNING")
    {
        return Err(ZqlError::conflict(
            ErrorCode::BackupAlreadyRunning,
            ApiMsg::BackupWaitUntilFinished.text(),
        )
        .into());
    }
    Ok(())
}

fn check_task(
    state: &ServerState,
    ctx: &AuthContext,
    id: i64,
    execute: bool,
) -> ApiResult<zql_core::BackupTask> {
    ctx.require_authenticated()?;
    let task = state.services.store.get_backup_task(id)?;
    ctx.require_permissions(
        &state.services.store,
        task.connection_id,
        &[Perm::BackupRestore],
    )?;
    if execute
        && (task.tool_path.is_some()
            || task.extra_args.is_some()
            || task.storage_profile_id.is_some()
            || !matches!(task.backup_method.as_str(), "SQL" | "LOGICAL" | ""))
    {
        ctx.require_admin()?;
    }
    Ok(task)
}

fn deserialize_optional_nullable_i32<'de, D>(
    deserializer: D,
) -> Result<Option<Option<i32>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Some(Option::<i32>::deserialize(deserializer)?))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BackupTaskApiRequest {
    #[serde(flatten)]
    base: BackupTaskRequest,
    #[serde(default, deserialize_with = "deserialize_optional_nullable_i32")]
    retention_days: Option<Option<i32>>,
}

fn save(
    state: &ServerState,
    ctx: &AuthContext,
    id: Option<i64>,
    api_req: BackupTaskApiRequest,
) -> ApiResult<Json<Value>> {
    let mut req = api_req.base;
    let retention_days = api_req.retention_days;
    ctx.require_permissions(
        &state.services.store,
        req.connection_id,
        &[Perm::BackupRestore],
    )?;
    if let Some(id) = id {
        check_task(state, ctx, id, true)?;
        ensure_idle(state, id)?;
    }
    if let Some(Some(days)) = retention_days
        && days <= 0
    {
        return Err(
            ZqlError::bad_request("Backup retentionDays must be a positive integer").into(),
        );
    }
    if req
        .tool_path
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty())
        || req
            .extra_args
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
    {
        return Err(ZqlError::bad_request(ApiMsg::RemoteBackupNoLocalToolPath.text()).into());
    }
    req.tool_path = None;
    req.extra_args = None;
    if req.backup_method.trim().is_empty() {
        req.backup_method = "SQL".into()
    }
    if !matches!(
        req.backup_method.trim().to_ascii_uppercase().as_str(),
        "SQL" | "LOGICAL"
    ) || req.storage_profile_id.is_some()
    {
        ctx.require_admin()?;
    }
    let mut saved = state.services.ops.backup.save_task(id, &req, &ctx.actor)?;
    if let Some(days_opt) = retention_days {
        saved = state
            .services
            .ops
            .backup
            .set_task_retention_days(saved.id, days_opt)?;
    }
    Ok(Json(json!(saved)))
}

pub(super) async fn post_backup_task(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(req): Json<BackupTaskApiRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    Ok((StatusCode::CREATED, save(&state, &ctx, None, req)?))
}

pub(super) async fn update_backup_task(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(req): Json<BackupTaskApiRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    save(&state, &ctx, Some(id), req)
}

#[derive(Deserialize)]
pub(super) struct Toggle {
    enabled: bool,
}

pub(super) async fn toggle_backup_task(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(q): Json<Toggle>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    check_task(&state, &ctx, id, true)?;
    Ok(Json(json!(
        state.services.store.set_backup_enabled(id, q.enabled)?
    )))
}

fn history_view(row: &BackupHistoryRecord) -> Value {
    let mut value = json!(row);
    if let Some(obj) = value.as_object_mut() {
        for field in ["filePath", "stagingFilePath", "remotePath"] {
            obj.remove(field);
        }
    }
    value
}

pub(super) async fn post_backup_run(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    check_task(&state, &ctx, id, true)?;
    let history = state.services.ops.backup.submit(id, ctx.actor).await?;
    let task = state.services.store.get_backup_task(id)?;
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({"task":task,"execution":history_view(&history)})),
    ))
}

pub(super) async fn post_backup_prune(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    let task = check_task(&state, &ctx, id, true)?;
    ensure_idle(&state, id)?;
    let pruned = state.services.ops.backup.prune_task_retention(id).await?;
    let _ = crate::security::append_audit_with_context(
        &state.services.store,
        zql_store::NewAuditEvent {
            actor: ctx.actor,
            action: "BACKUP_PRUNE".into(),
            connection_id: Some(task.connection_id),
            target: Some(format!("backup:{id}")),
            detail: Some(format!("pruned={pruned}")),
            ..Default::default()
        },
    );
    Ok(Json(json!({"ok": true, "pruned": pruned})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Page {
    connection_id: Option<i64>,
    keyword: Option<String>,
    status: Option<String>,
    namespace_name: Option<String>,
    page: Option<usize>,
    page_size: Option<usize>,
    limit: Option<usize>,
}
impl Page {
    fn size(&self) -> usize {
        self.page_size.or(self.limit).unwrap_or(50).clamp(1, 1000)
    }
    fn offset(&self) -> usize {
        self.page.unwrap_or(0).saturating_mul(self.size())
    }
    fn response(&self, mut items: Vec<Value>) -> Value {
        let more = items.len() > self.size();
        items.truncate(self.size());
        json!({"items":items,"hasMore":more,"page":self.page.unwrap_or(0),"pageSize":self.size()})
    }
    fn connection(&self, state: &ServerState, ctx: &AuthContext) -> ApiResult<i64> {
        let id = self
            .connection_id
            .ok_or_else(|| ZqlError::bad_request(ApiMsg::ConnectionRequired.text()))?;
        ctx.require_permissions(&state.services.store, id, &[Perm::BackupRestore])?;
        Ok(id)
    }
    fn matches(&self, name: &str) -> bool {
        self.keyword
            .as_deref()
            .is_none_or(|s| name.to_lowercase().contains(&s.trim().to_lowercase()))
    }
}

pub(super) async fn backup_task_page(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(q): Query<Page>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    let cid = q.connection(&state, &ctx)?;
    let items = state
        .services
        .store
        .list_backup_tasks(Some(cid))?
        .into_iter()
        .filter(|t| {
            q.matches(&t.name)
                && q.status
                    .as_deref()
                    .is_none_or(|s| match s.to_ascii_uppercase().as_str() {
                        "" | "ALL" => true,
                        "ENABLED" => t.enabled,
                        "DISABLED" => !t.enabled,
                        other => t.last_status.as_deref() == Some(other),
                    })
        })
        .skip(q.offset())
        .take(q.size() + 1)
        .map(|t| json!(t))
        .collect();
    Ok(Json(q.response(items)))
}

fn history_page(
    state: &ServerState,
    cid: i64,
    task: Option<i64>,
    q: &Page,
) -> ApiResult<Json<Value>> {
    let rows = state.services.store.backup_history_rows(
        task,
        None,
        Some(cid),
        q.size() + 1,
        q.offset(),
    )?;
    Ok(Json(q.response(rows.iter().map(history_view).collect())))
}
pub(super) async fn connection_history(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(q): Query<Page>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    if let Some(cid) = q.connection_id {
        ctx.require_permissions(&state.services.store, cid, &[Perm::BackupRestore])?;
        return history_page(&state, cid, None, &q);
    }
    ctx.require_authenticated()?;
    let is_unscoped_admin = ctx.is_admin()
        && ctx
            .pat
            .as_ref()
            .is_none_or(|p| p.connection_scope.eq_ignore_ascii_case("ALL"));
    let rows = if is_unscoped_admin {
        state
            .services
            .store
            .backup_history_rows(None, None, None, q.size() + 1, q.offset())?
    } else {
        let visible_conn_ids: Vec<i64> = state
            .services
            .engine
            .list_connections()?
            .into_iter()
            .filter(|c| ctx.has_permissions(&state.services.store, c.id, &[Perm::BackupRestore]))
            .map(|c| c.id)
            .collect();
        state.services.store.backup_history_for_connections(
            &visible_conn_ids,
            q.size() + 1,
            q.offset(),
        )?
    };
    Ok(Json(q.response(rows.iter().map(history_view).collect())))
}

pub(super) async fn get_backup_history(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Query(q): Query<Page>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    let task = check_task(&state, &ctx, id, false)?;
    history_page(&state, task.connection_id, Some(id), &q)
}

fn checked_row(
    state: &ServerState,
    ctx: &AuthContext,
    id: i64,
    hid: i64,
) -> ApiResult<BackupHistoryRecord> {
    let task = check_task(state, ctx, id, false)?;
    let row = state.services.store.get_backup_history(hid)?;
    if row.task_id != id || row.connection_id != task.connection_id {
        return Err(ZqlError::not_found(
            ErrorCode::NotFound,
            ApiMsg::BackupHistoryNotInTask.text(),
        )
        .into());
    }
    Ok(row)
}

pub(super) async fn verify_history(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path((id, hid)): Path<(i64, i64)>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    let row = checked_row(&state, &ctx, id, hid)?;
    Ok(Json(json!(
        state
            .services
            .ops
            .backup
            .verify_history(&row, &ctx.actor)
            .await?
    )))
}
pub(super) async fn cancel_history(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path((id, hid)): Path<(i64, i64)>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    let mut row = checked_row(&state, &ctx, id, hid)?;
    if row.status == "RUNNING" {
        row.cancel_requested = state.services.ops.backup.cancel_run(&row).await;
    }
    Ok(Json(history_view(&row)))
}
pub(super) async fn retry_history(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path((id, hid)): Path<(i64, i64)>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_admin()?;
    let row = checked_row(&state, &ctx, id, hid)?;
    Ok(Json(history_view(
        &state
            .services
            .ops
            .backup
            .retry_upload(&row, &ctx.actor)
            .await?,
    )))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DeleteFile {
    #[serde(default)]
    delete_file: bool,
}

pub(super) async fn delete_history(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path((id, hid)): Path<(i64, i64)>,
    Query(q): Query<DeleteFile>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    let row = checked_row(&state, &ctx, id, hid)?;
    ensure_idle(&state, id)?;
    if q.delete_file {
        if row.remote_path.is_some() {
            return Err(
                ZqlError::bad_request(ApiMsg::RemoteBackupFileManageViaStorage.text()).into(),
            );
        }
        let handle = state.services.ops.backup.materialize(&row).await?;
        tokio::fs::remove_file(&handle.path)
            .await
            .map_err(|_| ZqlError::internal(ApiMsg::DeleteBackupFileFailed.text()))?;
    }
    state.services.store.delete_backup_history(id, hid)?;
    Ok(Json(
        json!({"ok":true,"message":ApiMsg::BackupHistoryDeleted.text()}),
    ))
}

pub(super) async fn delete_history_by_id(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(hid): Path<i64>,
    Query(q): Query<DeleteFile>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_authenticated()?;
    let row = state.services.store.get_backup_history(hid)?;
    ctx.require_permissions(&state.services.store, row.connection_id, &[Perm::BackupRestore])?;
    if row.status.eq_ignore_ascii_case("RUNNING") {
        return Err(ZqlError::conflict(
            ErrorCode::BackupAlreadyRunning,
            ApiMsg::BackupWaitUntilFinished.text(),
        )
        .into());
    }
    if state.services.store.get_backup_task(row.task_id).is_ok() {
        ensure_idle(&state, row.task_id)?;
    }
    if q.delete_file {
        if row.remote_path.is_some() {
            return Err(
                ZqlError::bad_request(ApiMsg::RemoteBackupFileManageViaStorage.text()).into(),
            );
        }
        let handle = state.services.ops.backup.materialize(&row).await?;
        tokio::fs::remove_file(&handle.path)
            .await
            .map_err(|_| ZqlError::internal(ApiMsg::DeleteBackupFileFailed.text()))?;
    }
    state.services.store.delete_backup_history_by_id(hid)?;
    Ok(Json(
        json!({"ok":true,"message":ApiMsg::BackupHistoryDeleted.text()}),
    ))
}

async fn download(state: &ServerState, row: &BackupHistoryRecord) -> ApiResult<Response> {
    if row.status != "SUCCESS" {
        return Err(ZqlError::bad_request(ApiMsg::BackupDownloadSuccessOnly.text()).into());
    }
    let handle = state.services.ops.backup.materialize(row).await?;
    let file = tokio::fs::File::open(&handle.path)
        .await
        .map_err(|_| ZqlError::bad_request(ApiMsg::BackupFileUnreadable.text()))?;
    let chunks = tokio_util::io::ReaderStream::new(file);
    let stream = futures::StreamExt::map(chunks, move |chunk| {
        let _guard = &handle;
        chunk
    });
    let mut response = axum::body::Body::from_stream(stream).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    if let Ok(disposition) =
        HeaderValue::from_str(&format!("attachment; filename=\"backup-{}.sql\"", row.id))
    {
        response
            .headers_mut()
            .insert(header::CONTENT_DISPOSITION, disposition);
    }
    Ok(response)
}

pub(super) async fn download_history(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path((id, hid)): Path<(i64, i64)>,
) -> ApiResult<Response> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    download(&state, &checked_row(&state, &ctx, id, hid)?).await
}
pub(super) async fn download_latest(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Response> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    let task = check_task(&state, &ctx, id, false)?;
    let row = state
        .services
        .store
        .backup_history_rows(Some(id), None, Some(task.connection_id), 1000, 0)?
        .into_iter()
        .find(|r| r.status == "SUCCESS")
        .ok_or_else(|| {
            ZqlError::not_found(
                ErrorCode::ArtifactFileMissing,
                ApiMsg::BackupTaskNoSuccessRecord.text(),
            )
        })?;
    download(&state, &row).await
}

pub(super) async fn backup_targets(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    axum::extract::OriginalUri(uri): axum::extract::OriginalUri,
    Query(q): Query<Page>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_permissions(&state.services.store, id, &[Perm::BackupRestore])?;
    let engine = &state.services.engine;
    let profile = engine.get_connection(id)?;
    let dialect = engine
        .dialects
        .dialect_for(profile.db_type, &profile.jdbc_url);
    let current = engine
        .pools
        .borrow(id)
        .await?
        .session()
        .current_namespace()
        .await?
        .or(profile.default_schema);
    let tables = uri.path().ends_with("/tables");
    let names = if tables {
        let ns = q
            .namespace_name
            .as_deref()
            .ok_or_else(|| ZqlError::bad_request(ApiMsg::NamespaceRequired.text()))?;
        engine
            .metadata
            .list_all_objects(id, Some(ns))
            .await?
            .into_iter()
            .filter(|o| o.object_type.eq_ignore_ascii_case("TABLE"))
            .map(|o| o.name)
            .collect::<Vec<_>>()
    } else {
        engine.metadata.list_namespaces(id).await?
    };
    let filtered: Vec<_> = names.into_iter().filter(|n| q.matches(n)).collect();
    let mut page = q.response(
        filtered
            .iter()
            .skip(q.offset())
            .take(q.size() + 1)
            .map(|n| json!({"name":n,"current":!tables && current.as_ref()==Some(n)}))
            .collect(),
    );
    page["namespaceKind"] = json!(dialect.namespace_kind());
    page["currentNamespace"] = json!(current);
    page["namespaceName"] = json!(q.namespace_name);
    page["total"] = json!(filtered.len());
    page["totalExact"] = json!(true);
    Ok(Json(page))
}

pub(super) fn storage_response(profile: &zql_store::StorageProfileRecord) -> Value {
    let mut value = json!(profile);
    value["type"] = json!(profile.storage_type);
    value["nfsGroups"] = json!(
        profile
            .nfs_groups
            .as_deref()
            .unwrap_or_default()
            .split(',')
            .filter_map(|s| s.trim().parse::<u32>().ok())
            .collect::<Vec<_>>()
    );
    value
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct StorageProfileTestRequest {
    #[serde(default)]
    profile_id: Option<i64>,
    #[serde(flatten)]
    base: StorageProfileRequest,
}

pub(super) async fn test_storage_draft(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(payload): Json<StorageProfileTestRequest>,
) -> ApiResult<Json<Value>> {
    resolve_auth_context(&state, &headers, true)?.require_admin()?;
    let req = payload.base;
    let secrets = if let Some(pid) = payload.profile_id {
        let saved = state.services.store.get_storage_profile(pid)?;
        let existing = state.services.store.get_storage_profile_secrets(pid)?;
        zql_ops::resolve_storage_draft_test_secrets(Some((&saved, &existing)), &req)?
    } else {
        zql_ops::resolve_storage_draft_test_secrets(None, &req)?
    };
    let profile = zql_ops::build_storage_draft_record(payload.profile_id, &req, &secrets);
    let storage = BackupStorageRegistry::for_profile(profile, secrets)?;
    Ok(Json(
        json!({"ok":true,"message":storage.test_connection().await?}),
    ))
}

pub(super) async fn pool_settings(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    resolve_auth_context(&state, &headers, false)?.require_admin()?;
    Ok(Json(json!(
        state.services.store.get_remote_pool_settings()?
    )))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PoolSize {
    maximum_pool_size: i32,
}

pub(super) async fn update_pool_settings(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(q): Json<PoolSize>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_admin()?;
    if !(1..=100).contains(&q.maximum_pool_size) {
        return Err(ZqlError::bad_request(ApiMsg::PoolSizeRangeInvalid.text()).into());
    }
    let result = state
        .services
        .engine
        .update_pool_settings(q.maximum_pool_size, &ctx.actor)
        .await?;
    Ok(Json(json!(result)))
}
