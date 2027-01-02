use super::*;
use zql_core::cron_eval::CronSchedule;
use zql_ops::parse_timezone;
pub(super) async fn get_scheduled_queries(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(query): Query<ScheduledQueryQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    if let Some(connection_id) = query.connection_id {
        ctx.require_permissions(
            &state.services.store,
            connection_id,
            &[Perm::Query, Perm::Export],
        )?;
    }
    let records = state
        .services
        .store
        .list_scheduled_queries(query.connection_id)?;
    let records: Vec<_> = records
        .into_iter()
        .filter(|record| {
            ctx.has_permissions(
                &state.services.store,
                record.connection_id,
                &[Perm::Query, Perm::Export],
            )
        })
        .map(|task| task_response(&task))
        .collect();
    Ok(Json(
        serde_json::to_value(records).unwrap_or_else(|_| json!([])),
    ))
}

pub(super) async fn post_scheduled_query(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(mut request): Json<ScheduledQueryCreateRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_authenticated()?;
    ctx.require_permissions(
        &state.services.store,
        request.connection_id,
        &[Perm::Query, Perm::Export],
    )?;
    request.production_confirmation = request
        .production_confirmation
        .or_else(|| extract_production_confirmation(&headers));
    request.actor = Some(ctx.actor);
    let record = state.services.ops.scheduled_query.create(&request)?;
    Ok((StatusCode::CREATED, Json(task_response(&record))))
}

pub(super) async fn delete_scheduled_query(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_authenticated()?;
    let record = state.services.store.get_scheduled_query(id)?;
    ctx.require_permissions(
        &state.services.store,
        record.connection_id,
        &[Perm::Query, Perm::Export],
    )?;
    state.services.ops.scheduled_query.delete(id, &ctx.actor)?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn post_scheduled_query_run(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_authenticated()?;
    let record = state.services.store.get_scheduled_query(id)?;
    ctx.require_permissions(
        &state.services.store,
        record.connection_id,
        &[Perm::Query, Perm::Export],
    )?;
    let run = state
        .services
        .ops
        .scheduled_query
        .run_now(&record, &ctx.actor)
        .await?;
    let mut value = task_response(&state.services.store.get_scheduled_query(id)?);
    value["run"] = public_run(&run);
    value["status"] = json!(run.status);
    Ok(Json(value))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(super) struct ScheduledQueryRunsFilter {
    connection_id: Option<i64>,
    limit: Option<usize>,
}

pub(super) async fn get_scheduled_query_runs_for_connection(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(query): Query<ScheduledQueryRunsFilter>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    if let Some(cid) = query.connection_id {
        ctx.require_permissions(&state.services.store, cid, &[Perm::Query, Perm::Export])?;
    }
    let runs = state
        .services
        .store
        .list_scheduled_query_runs_for_connection(query.connection_id, query.limit.unwrap_or(100))?;
    let filtered: Vec<Value> = runs
        .iter()
        .filter(|run| {
            ctx.has_permissions(
                &state.services.store,
                run.connection_id,
                &[Perm::Query, Perm::Export],
            )
        })
        .map(public_run)
        .collect();
    Ok(Json(json!(filtered)))
}

pub(super) async fn get_scheduled_query_runs(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Query(query): Query<LimitQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    let record = state.services.store.get_scheduled_query(id)?;
    ctx.require_permissions(
        &state.services.store,
        record.connection_id,
        &[Perm::Query, Perm::Export],
    )?;
    let runs = state
        .services
        .store
        .list_scheduled_query_runs(id, query.limit.unwrap_or(100))?;
    Ok(Json(json!(runs.iter().map(public_run).collect::<Vec<_>>())))
}

fn public_run(run: &zql_store::ScheduledQueryRunRecord) -> Value {
    let mut value = json!(run);
    if let Some(obj) = value.as_object_mut() {
        obj.remove("filePath");
    }
    value
}

fn task_response(task: &zql_store::ScheduledQueryRecord) -> Value {
    let next = if task.enabled {
        CronSchedule::parse(&task.cron).ok().and_then(|cron| {
            let tz = parse_timezone(Some(&task.schedule_zone)).ok()?;
            cron.next_after(Utc::now(), &tz)
        })
    } else {
        None
    };
    let mut value = json!(task);
    value["sql"] = json!(task.sql_text);
    value["task"] = value.clone();
    value["nextRunAt"] = json!(next);
    value
}

fn accessible_task(
    state: &ServerState,
    ctx: &crate::auth::AuthContext,
    id: i64,
) -> ApiResult<zql_store::ScheduledQueryRecord> {
    ctx.require_authenticated()?;
    let record = state.services.store.get_scheduled_query(id)?;
    ctx.require_permissions(
        &state.services.store,
        record.connection_id,
        &[Perm::Query, Perm::Export],
    )?;
    Ok(record)
}

pub(super) async fn update_scheduled_query(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(mut req): Json<ScheduledQueryCreateRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    let old = accessible_task(&state, &ctx, id)?;
    if old.connection_id != req.connection_id {
        return Err(
            ZqlError::bad_request(ApiMsg::ScheduledQueryCannotChangeConnection.text()).into(),
        );
    }
    req.actor = Some(ctx.actor);
    req.production_confirmation = req
        .production_confirmation
        .or_else(|| extract_production_confirmation(&headers));
    Ok(Json(task_response(
        &state.services.ops.scheduled_query.save(Some(id), &req)?,
    )))
}

#[derive(Deserialize)]
pub(super) struct ToggleQuery {
    enabled: bool,
}

pub(super) async fn toggle_scheduled_query(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Query(q): Query<ToggleQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    let record = accessible_task(&state, &ctx, id)?;
    if q.enabled && !record.production_confirmed {
        ExecutionGuard::check_production(
            &state.services.store.get_connection(record.connection_id)?,
            None,
        )?;
    }
    Ok(Json(task_response(
        &state
            .services
            .store
            .set_scheduled_query_enabled(id, q.enabled)?,
    )))
}

pub(super) async fn cancel_scheduled_query(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    accessible_task(&state, &ctx, id)?;
    state
        .services
        .ops
        .coordinator
        .cancel(&format!("sched_query:{id}"))
        .await;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn download_scheduled_query(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path((id, run_id)): Path<(i64, i64)>,
) -> ApiResult<Response> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    let task = accessible_task(&state, &ctx, id)?;
    let file_name =
        state
            .services
            .store
            .scheduled_query_download(id, run_id, task.connection_id)?;
    let missing = || {
        ZqlError::not_found(
            ErrorCode::ArtifactFileMissing,
            ApiMsg::ExportFileMissingOrInaccessible.text(),
        )
    };
    let root = state
        .services
        .ops
        .scheduled_query
        .task_export_dir(id)
        .canonicalize()
        .map_err(|_| missing())?;
    let path = root
        .join(&file_name)
        .canonicalize()
        .map_err(|_| missing())?;
    let exports = state
        .services
        .store
        .home()
        .exports_dir()
        .canonicalize()
        .map_err(|_| missing())?;
    if root.parent() != Some(exports.as_path())
        || path.parent() != Some(root.as_path())
        || path.file_name().and_then(|v| v.to_str()) != Some(file_name.as_str())
        || !path.is_file()
    {
        return Err(missing().into());
    }
    let content_type = path
        .extension()
        .and_then(|ext| ext.to_str())
        .and_then(|ext| ext.parse::<ExportFormat>().ok())
        .map_or("application/octet-stream", |f| f.content_type());
    let file = tokio::fs::File::open(&path).await.map_err(|_| missing())?;
    let stream = tokio_util::io::ReaderStream::new(file);
    let mut resp = axum::body::Body::from_stream(stream).into_response();
    if let Ok(ct) = HeaderValue::from_str(content_type) {
        resp.headers_mut().insert(header::CONTENT_TYPE, ct);
    }
    if let Ok(cd) = HeaderValue::from_str(&format!(
        "attachment; filename=\"{}\"",
        file_name.replace('"', "_")
    )) {
        resp.headers_mut().insert(header::CONTENT_DISPOSITION, cd);
    }
    resp.headers_mut()
        .insert("x-export-truncated", HeaderValue::from_static("false"));
    Ok(resp)
}

fn exports_for(
    state: &ServerState,
    ctx: &crate::auth::AuthContext,
    snap: zql_ops::ActiveOperationsSnapshot,
    filter: Option<i64>,
) -> Vec<Value> {
    snap.items.into_iter().filter_map(|item|{
        let id=item.connection_id?;
        if item.kind!=OperationKind::ScheduledQuery || filter.is_some_and(|f| f!=id) ||
            !ctx.has_permissions(&state.services.store,id,&[Perm::Query,Perm::Export]){return None}
        let task_id=item.id.strip_prefix("sched_query:")?.parse::<i64>().ok()?;
        Some(json!({"taskId":task_id,"connectionId":id,"taskName":item.title,"startedAt":item.started_at,"status":item.status}))
    }).collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum StreamScope {
    AllOperations,
    RestoreOperations,
    ScheduledExports,
}

pub(super) fn stream_payload(
    state: &ServerState,
    ctx: &crate::auth::AuthContext,
    snap: zql_ops::ActiveOperationsSnapshot,
    filter: Option<i64>,
    scope: StreamScope,
) -> Value {
    match scope {
        StreamScope::ScheduledExports => {
            json!({"backups":[],"restores":[],"sqlFiles":[],"exports":exports_for(state,ctx,snap,filter)})
        }
        StreamScope::RestoreOperations => json!(visible_operations(state, ctx, snap, filter)),
        StreamScope::AllOperations => json!(visible_general_operations(state, ctx, snap, filter)),
    }
}

pub(super) async fn active_scheduled_queries(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(q): Query<ActiveOpsQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    if let Some(id) = q.connection_id {
        ctx.require_permissions(&state.services.store, id, &[Perm::Query, Perm::Export])?;
    }
    let snap = state
        .services
        .ops
        .coordinator
        .snapshot(q.connection_id)
        .await;
    Ok(Json(json!(exports_for(
        &state,
        &ctx,
        snap,
        q.connection_id
    ))))
}
