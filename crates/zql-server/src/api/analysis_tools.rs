use super::*;
use axum::http::Method;

#[derive(Deserialize)]
pub(super) struct Search {
    mode: Option<String>,
    #[serde(flatten)]
    req: zql_ops::DataSearchRequest,
}
pub(super) async fn search_data(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(Search { mode, mut req }): Json<Search>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_permissions(&state.services.store, req.connection_id, &[Perm::Query])?;
    req.actor = Some(ctx.actor);
    req.production_confirmation = req
        .production_confirmation
        .or_else(|| extract_production_confirmation(&headers));
    let exact = mode
        .as_deref()
        .is_some_and(|m| m.eq_ignore_ascii_case("EQUALS"));
    let result = state
        .services
        .ops
        .data_search
        .search_mode(&req, exact)
        .await?;
    let needle = req.keyword.trim().to_lowercase();
    let tables:Vec<_>=result.hits.iter().map(|hit|{
        let columns:Vec<_>=hit.columns.iter().enumerate().filter_map(|(i,name)|{
            let mut matches=hit.sample_rows.iter().filter_map(|row|row.get(i))
                .filter(|v|!v.is_null()).map(CellValue::as_display_string).filter(|s|{
                    if exact {s.to_lowercase()==needle}else{s.to_lowercase().contains(&needle)}
                });
            let sample=matches.next()?;
            Some(json!({"column":name,"rows":1+matches.count(),"sample":sample}))
        }).collect();
        json!({"schemaName":req.schema_name,"tableName":hit.table_name,"matchedRows":hit.sample_rows.len(),
            "truncated":hit.truncated_rows,"columns":columns,"sql":hit.drill_down_sql})
    }).collect();
    Ok(Json(
        json!({"keyword":result.keyword,"schemaName":req.schema_name,"scannedTables":result.scanned_tables,
        "totalTables":result.total_tables,"matchedTables":tables.len(),"complete":result.complete,
        "stopReason":result.stop_reason,"tables":tables,"warnings":result.warnings}),
    ))
}

pub(super) async fn transfer_data(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(mut req): Json<zql_ops::DataTransferRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_permissions(
        &state.services.store,
        req.source_connection_id,
        &[Perm::Query, Perm::Export],
    )?;
    ctx.require_permissions(
        &state.services.store,
        req.target_connection_id,
        &[Perm::DataWrite],
    )?;
    req.actor = Some(ctx.actor);
    req.target_production_confirmation = req
        .target_production_confirmation
        .or_else(|| extract_production_confirmation(&headers));
    req.source_production_confirmation = req
        .source_production_confirmation
        .or_else(|| {
            headers
                .get("x-source-production-confirmation")
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        })
        .or_else(|| extract_production_confirmation(&headers));
    let result = state.services.ops.data_transfer.transfer(&req).await?;
    Ok(Json(json!(result)))
}

pub(super) async fn prepare_transfer_data(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(mut req): Json<zql_ops::DataTransferRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_permissions(
        &state.services.store,
        req.source_connection_id,
        &[Perm::Query, Perm::Export],
    )?;
    ctx.require_permissions(
        &state.services.store,
        req.target_connection_id,
        &[Perm::DataWrite],
    )?;
    req.actor = Some(ctx.actor);
    req.target_production_confirmation = req
        .target_production_confirmation
        .or_else(|| extract_production_confirmation(&headers));
    req.source_production_confirmation = req
        .source_production_confirmation
        .or_else(|| {
            headers
                .get("x-source-production-confirmation")
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        })
        .or_else(|| extract_production_confirmation(&headers));
    let prepared = state
        .services
        .ops
        .data_transfer
        .prepare_transfer(&req)
        .await?;
    let mut val = json!(prepared);
    if let Some(obj) = val.as_object_mut() {
        obj.remove("filePath");
        if let Some(exec) = obj.get_mut("execution").and_then(Value::as_object_mut) {
            exec.remove("filePath");
        }
    }
    Ok((StatusCode::ACCEPTED, Json(val)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Comparison {
    source_connection_id: i64,
    source_table: String,
    source_schema: Option<String>,
    target_connection_id: i64,
    target_table: Option<String>,
    target_schema: Option<String>,
    key_columns: Option<Vec<String>>,
    include_deletes: Option<bool>,
    max_rows: Option<usize>,
}

pub(super) async fn compare_data(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(q): Json<Comparison>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    let endpoint = |id, schema: &Option<String>| -> ApiResult<Value> {
        ctx.require_permissions(&state.services.store, id, &[Perm::Query])?;
        let conn = state.services.store.get_connection(id)?;
        Ok(
            json!({"connectionId":id,"connectionName":conn.name,"dbType":conn.db_type.code(),"schemaName":schema}),
        )
    };
    let source = endpoint(q.source_connection_id, &q.source_schema)?;
    let target = endpoint(q.target_connection_id, &q.target_schema)?;
    let req = zql_ops::DataDiffRequest {
        source_connection_id: q.source_connection_id,
        source_schema: q.source_schema,
        target_connection_id: q.target_connection_id,
        target_schema: q.target_schema,
        target_table: q
            .target_table
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| q.source_table.clone()),
        source_table: q.source_table,
        include_delete: q.include_deletes.unwrap_or(false),
        max_rows: q.max_rows,
        actor: Some(ctx.actor),
    };
    let result = state
        .services
        .ops
        .data_diff
        .compare_by_keys(&req, q.key_columns.as_deref().unwrap_or_default())
        .await?;
    let rows:Vec<_>=result.changes.iter().map(|change|{
        let kind=match change.kind.as_str(){"SOURCE_ONLY"=>"ONLY_IN_SOURCE","TARGET_ONLY"=>"ONLY_IN_TARGET",_=>"DIFFERENT"};
        let cols=if change.changed_columns.is_empty(){&result.compared_columns}else{&change.changed_columns};
        let values=|map:&Option<HashMap<String,CellValue>>|->Vec<_>{
            cols.iter().map(|k|map.as_ref().and_then(|m|m.get(k)).filter(|v|!v.is_null()).map(CellValue::as_display_string)).collect()
        };
        json!({"key":change.key.iter().map(|(_,v)|v.as_display_string()).collect::<Vec<_>>(),"columns":cols,
            "change":kind,"sourceValues":values(&change.source_values),"targetValues":values(&change.target_values)})
    }).collect();
    Ok(Json(
        json!({"source":source,"target":target,"sourceTable":req.source_table,"targetTable":req.target_table,
        "keyColumns":result.key_columns,"columns":result.compared_columns,"summary":{
            "onlyInSource":result.source_only_count,"onlyInTarget":result.target_only_count,
            "different":result.modified_count,"identical":result.identical_count},
        "rows":rows,"script":result.sync_script.lines().collect::<Vec<_>>(),"truncated":result.truncated,"warnings":result.warnings}),
    ))
}

pub(super) fn snapshot_summary(s: &zql_store::SchemaSnapshotRecord) -> Value {
    json!({"id":s.id,"connectionId":s.connection_id,"schemaName":s.schema_name,"label":s.label,"tableCount":s.table_count,
        "checksum":s.checksum_sha256,"capturedBy":s.captured_by,"capturedAt":s.captured_at,"lastSeenAt":s.last_seen_at})
}
pub(super) async fn capture_snapshot(
    state: State<ServerState>,
    headers: HeaderMap,
    Query(q): Query<SchemaSnapshotCaptureRequest>,
) -> ApiResult<Json<Value>> {
    post_schema_snapshot(state, headers, Json(q)).await
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Drift {
    target_snapshot_id: Option<i64>,
}

pub(super) async fn snapshot_drift(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Query(q): Query<Drift>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    let resolve = |id| -> ApiResult<_> {
        let row = state.services.store.get_schema_snapshot(id)?;
        ctx.require_permissions(
            &state.services.store,
            row.connection_id,
            &[Perm::ViewMetadata],
        )?;
        Ok(row)
    };
    let baseline = resolve(id)?;
    let target = q.target_snapshot_id.map(resolve).transpose()?;
    let drift = state
        .services
        .ops
        .snapshots
        .drift_to(baseline.connection_id, id, q.target_snapshot_id, &ctx.actor)
        .await?;
    let diff = drift.diff;
    let audit = if ctx.is_admin() {
        drift.audit_events
    } else {
        vec![]
    };
    Ok(Json(
        json!({"baseline":snapshot_summary(&baseline),"target":target.as_ref().map(snapshot_summary),
        "targetLabel":target.as_ref().map_or("当前结构",|t|t.captured_at.as_str()),
        "summary":{"onlyInSource":diff.added_tables,"onlyInTarget":diff.removed_tables,
            "different":diff.modified_tables,"identical":diff.identical_tables},
        "tables":diff.items,"auditEvents":audit,"warnings":drift.warnings}),
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Target {
    connection_id: i64,
    schema_name: Option<String>,
    cron: String,
    schedule_zone: Option<String>,
    enabled: bool,
    keep_snapshots: Option<i32>,
}
pub(super) async fn snapshot_targets(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(q): Query<SchemaSnapshotQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_permissions(
        &state.services.store,
        q.connection_id,
        &[Perm::ViewMetadata],
    )?;
    Ok(Json(json!(
        state.services.store.snapshot_targets(q.connection_id)?
    )))
}
pub(super) async fn save_snapshot_target(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(q): Json<Target>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_permissions(
        &state.services.store,
        q.connection_id,
        &[Perm::ViewMetadata],
    )?;
    let tz = zql_core::cron_eval::parse_timezone(q.schedule_zone.as_deref())?;
    Ok(Json(json!(state.services.ops.snapshots.save_target(
        q.connection_id,
        q.schema_name.as_deref().unwrap_or_default(),
        &q.cron,
        tz.name(),
        q.enabled,
        q.keep_snapshots.unwrap_or(30),
        &ctx.actor
    )?)))
}
pub(super) async fn delete_snapshot_target(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_authenticated()?;
    let cid = state.services.store.snapshot_target_connection(id)?;
    ctx.require_permissions(&state.services.store, cid, &[Perm::ViewMetadata])?;
    state.services.store.delete_snapshot_target(id, cid)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Relation {
    left_table: String,
    left_column: String,
    right_table: String,
    right_column: String,
    status: Option<String>,
}

pub(super) async fn get_relations(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_permissions(&state.services.store, id, &[Perm::Query])?;
    Ok(Json(json!(state.services.engine.table_relations_view(id)?)))
}
pub(super) async fn change_relation(
    State(state): State<ServerState>,
    headers: HeaderMap,
    method: Method,
    Path(id): Path<i64>,
    Json(q): Json<Relation>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_permissions(&state.services.store, id, &[Perm::Query])?;
    let engine = &state.services.engine;
    if method == Method::DELETE {
        let key = zql_store::sql_dev::canonical_relation_key(
            &q.left_table,
            &q.left_column,
            &q.right_table,
            &q.right_column,
        );
        if let Some(row) = state
            .services
            .store
            .list_table_relations(id, None)?
            .into_iter()
            .find(|r| r.relation_key == key)
        {
            engine.remove_table_relation(id, row.id, &ctx.actor)?;
        }
    } else {
        let status = q.status.as_deref().unwrap_or("CONFIRMED");
        if !matches!(status, "REJECTED" | "CONFIRMED") {
            return Err(ZqlError::bad_request("关系状态应为 CONFIRMED 或 REJECTED。").into());
        }
        engine.decide_table_relation(
            id,
            &q.left_table,
            &q.left_column,
            &q.right_table,
            &q.right_column,
            status,
            &ctx.actor,
        )?;
    }
    Ok(Json(json!(engine.table_relations_view(id)?)))
}
