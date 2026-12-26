use super::*;
use crate::auth::AuthContext;
use std::sync::Arc;
use zql_core::ZqlResult;
use zql_ops::{
    MigrationAssessment, MigrationConflictMode, TableAssessment, migration::MigrationTask,
};
use zql_store::{MigrationArtifactRecord, MigrationJobRecord, NewAuditEvent};

pub(crate) type PlanCache = Arc<tokio::sync::Mutex<HashMap<String, Arc<Plan>>>>;
pub(crate) struct Plan {
    expires: i64,
    owner: (Option<i64>, String),
    request: MigrationAssessRequest,
    assessment: MigrationAssessment,
    options: Value,
    versions: Vec<(i64, String)>,
}

fn caller(ctx: &AuthContext) -> (Option<i64>, String) {
    (ctx.user.as_ref().map(|u| u.id), ctx.actor.clone())
}

fn authorize_plan(
    s: &ServerState,
    ctx: &AuthContext,
    r: &MigrationAssessRequest,
) -> ZqlResult<Vec<(i64, String)>> {
    ctx.require_authenticated()?;
    let store = &s.services.store;
    let mut versions = vec![];
    if let Some(id) = r.source_connection_id {
        ctx.require_permissions(store, id, &[Perm::Query, Perm::ViewMetadata, Perm::Export])?;
        versions.push((id, store.get_connection(id)?.updated_at));
    }
    if let Some(id) = r.target_connection_id {
        ctx.require_permissions(store, id, &[Perm::Ddl, Perm::DataWrite])?;
        versions.push((id, store.get_connection(id)?.updated_at));
    }
    if let Some(id) = r.source_artifact_id {
        ctx.require_admin()?;
        versions.push((id, s.services.ops.migration.get_artifact(id)?.checksum));
    }
    Ok(versions)
}

fn normalized_options(v: &Value) -> ZqlResult<zql_ops::MigrationOptions> {
    let mut options = json!(zql_ops::MigrationOptions::default());
    if let Some(fields) = v.as_object() {
        for (k, value) in fields {
            if !value.is_null() && options.get(k).is_some() {
                options[k] = value.clone();
            }
        }
    }
    if v["includeData"] == false {
        return Err(ZqlError::bad_request(
            ApiMsg::MigrationSchemaOnlyUnsupported.text(),
        ));
    }
    if v["includeIndexes"].is_boolean() {
        options["createIndexes"] = v["includeIndexes"].clone();
    }
    if v["verifyAfterMigration"] == false {
        options["verificationLevel"] = json!("NONE");
    } else if let Some(level) = v["verifyLevel"].as_str() {
        options["verificationLevel"] = json!(match level {
            "L1" => "L1_COUNT",
            "L2" => "L2_SAMPLED",
            "L3" => "L3_FULL_HASH",
            v => v,
        });
    }
    serde_json::from_value(options)
        .map_err(|_| ZqlError::bad_request(ApiMsg::MigrationOptionsInvalid.text()))
}

fn table_view(t: &TableAssessment) -> Value {
    let mut result = json!(t);
    let cols:Vec<_>=t.column_mappings.iter().map(|c|json!({"sourceName":c.source_column,"targetName":c.target_column,"sourceNativeType":c.source_type,
        "canonicalType":c.canonical_kind,"targetType":c.target_type,"overridden":c.overridden})).collect();
    result["tableId"] = json!(t.source_name);
    result["columnCount"] = json!(cols.len());
    result["indexCount"] = json!(t.target_index_ddls.len());
    result["detailsDeferred"] = json!(false);
    result["columns"] = json!(cols);
    result["createTableSql"] = json!([t.target_create_ddl]);
    result["postDataSql"] = json!(t.target_index_ddls);
    let mut findings: Vec<Value> = t
        .blocking_issues
        .iter()
        .map(|v| json!({"severity":"ERROR","message":v}))
        .collect();
    findings.extend(
        t.warnings
            .iter()
            .map(|v| json!({"severity":"WARNING","message":v})),
    );
    result["findings"] = json!(findings);
    result
}

pub(super) async fn post_migration_assess(
    State(s): State<ServerState>,
    h: HeaderMap,
    Json(mut raw): Json<Value>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&s, &h, true)?;
    ctx.require_authenticated()?;
    if !raw.is_object() {
        return Err(ZqlError::bad_request(ApiMsg::MigrationRequestInvalid.text()).into());
    }
    let options = raw
        .get("options")
        .filter(|v| !v.is_null())
        .cloned()
        .unwrap_or_else(|| json!({}));
    if !options.is_object() {
        return Err(ZqlError::bad_request(ApiMsg::MigrationOptionsMustBeObject.text()).into());
    }
    raw["options"] = json!(normalized_options(&options)?);
    if let Some(t) = options.get("selectedTables").filter(|v| !v.is_null()) {
        raw["tables"] = t.clone();
    }
    let mode = raw["mode"]
        .as_str()
        .unwrap_or(if !raw["sourceArtifactId"].is_null() {
            "IMPORT_ARTIFACT"
        } else if raw["targetConnectionId"].is_null() {
            "EXPORT_ARTIFACT"
        } else {
            "ONLINE_DIRECT"
        })
        .to_owned();
    let mut request: MigrationAssessRequest = serde_json::from_value(raw)
        .map_err(|_| ZqlError::bad_request(ApiMsg::MigrationCheckInputs.text()))?;
    let versions = authorize_plan(&s, &ctx, &request)?;
    match (
        mode.as_str(),
        request.source_connection_id,
        request.source_artifact_id,
        request.target_connection_id,
    ) {
        // 由迁移服务按有效命名空间和映射后的对象名统一判断同源冲突。
        ("ONLINE_DIRECT", Some(_), None, Some(_)) => {}
        ("EXPORT_ARTIFACT", Some(_), None, None) | ("IMPORT_ARTIFACT", None, Some(_), Some(_)) => {
            ctx.require_admin()?
        }
        _ => {
            return Err(
                ZqlError::bad_request(ApiMsg::MigrationModeSourceTargetMismatch.text()).into(),
            );
        }
    }
    request.options.production_confirmation = extract_production_confirmation(&h);
    request.options.source_production_confirmation = extract_source_production_confirmation(&h);
    let a = s.services.ops.migration.assess(&request).await?;
    request.options.production_confirmation = None;
    request.options.source_production_confirmation = None;
    let token = Uuid::new_v4().to_string();
    let mut result = json!(a);
    result["planToken"] = json!(token);
    result["mode"] = json!(mode);
    result["tables"] = json!(a.tables.iter().map(table_view).collect::<Vec<_>>());
    result["effectiveOptions"] = options.clone();
    result["canExecute"] = json!(a.ready);
    result["sameFamily"] = json!(a.source_db_type == a.target_db_type);
    result["summary"] = json!({"tableCount":a.tables.len(),"warningCount":a.program_object_warnings.len()+a.policy_warnings.len()});
    result["globalFindings"] = json!(
        a.program_object_warnings
            .iter()
            .chain(&a.policy_warnings)
            .map(|w| json!({"severity":"WARNING","message":w}))
            .collect::<Vec<_>>()
    );
    let now = Utc::now().timestamp();
    let mut cache = s.migration_plans.lock().await;
    cache.retain(|_, v| v.expires > now);
    if cache.len() >= 128 {
        return Err(ZqlError::new(
            429,
            ErrorCode::AccessDenied,
            ApiMsg::MigrationPlanCacheFull.text(),
        )
        .into());
    }
    cache.insert(
        token,
        Arc::new(Plan {
            expires: now + 600,
            owner: caller(&ctx),
            request,
            assessment: a,
            options,
            versions,
        }),
    );
    Ok(Json(result))
}

async fn load_plan(s: &ServerState, ctx: &AuthContext, token: &str) -> ZqlResult<Arc<Plan>> {
    ctx.require_authenticated()?;
    let plan = s
        .migration_plans
        .lock()
        .await
        .get(token)
        .cloned()
        .filter(|p| p.expires > Utc::now().timestamp() && p.owner == caller(ctx))
        .ok_or_else(|| {
            ZqlError::not_found(
                ErrorCode::NotFound,
                ApiMsg::MigrationPlanNotFoundOrExpired.text(),
            )
        })?;
    if authorize_plan(s, ctx, &plan.request)? != plan.versions {
        return Err(ZqlError::conflict(
            ErrorCode::StaleTableDesign,
            ApiMsg::MigrationInputsChangedReassess.text(),
        ));
    }
    Ok(plan)
}

pub(super) async fn plan_table(
    State(s): State<ServerState>,
    h: HeaderMap,
    Path((token, table)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&s, &h, false)?;
    let plan = load_plan(&s, &ctx, &token).await?;
    Ok(Json(
        plan.assessment
            .tables
            .iter()
            .find(|t| t.source_name == table)
            .map(table_view)
            .ok_or_else(|| {
                ZqlError::not_found(
                    ErrorCode::NotFound,
                    ApiMsg::MigrationPlanTableNotFound.text(),
                )
            })?,
    ))
}
pub(super) async fn plan_ddl(
    State(s): State<ServerState>,
    h: HeaderMap,
    Path(token): Path<String>,
) -> ApiResult<Response> {
    let ctx = resolve_auth_context(&s, &h, false)?;
    let plan = load_plan(&s, &ctx, &token).await?;
    let a = &plan.assessment;
    let mut ddl = String::new();
    for name in &a.execution_order {
        if let Some(t) = a.tables.iter().find(|t| &t.source_name == name) {
            ddl.push_str(t.target_create_ddl.trim_end_matches(';'));
            ddl.push_str(";\n");
        }
    }
    for t in &a.tables {
        for stmt in &t.target_index_ddls {
            ddl.push_str(stmt.trim_end_matches(';'));
            ddl.push_str(";\n");
        }
    }
    Ok((
        [
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"migration.sql\"",
            ),
            (header::CONTENT_TYPE, "application/sql; charset=utf-8"),
        ],
        ddl,
    )
        .into_response())
}

pub(super) async fn start_migration(
    State(s): State<ServerState>,
    h: HeaderMap,
    Json(body): Json<Value>,
) -> ApiResult<Response> {
    let ctx = resolve_auth_context(&s, &h, true)?;
    ctx.require_authenticated()?;
    let Some(token) = body["planToken"].as_str() else {
        let direct = serde_json::from_value(body)
            .map_err(|_| ZqlError::bad_request(ApiMsg::MigrationAssessRequired.text()))?;
        return Ok(post_migration_direct(State(s), h, Json(direct))
            .await?
            .into_response());
    };
    let plan = load_plan(&s, &ctx, token).await?;
    let mut r = plan.request.clone();
    if let Some(opts) = body.get("options").filter(|o| !o.is_null()) {
        for (k, v) in opts
            .as_object()
            .ok_or_else(|| ZqlError::bad_request(ApiMsg::MigrationOptionsFormatInvalid.text()))?
        {
            if !v.is_null() && plan.options.get(k) != Some(v) {
                return Err(ZqlError::conflict(
                    ErrorCode::StaleTableDesign,
                    ApiMsg::MigrationOptionsChangedReassess.text(),
                )
                .into());
            }
        }
    }
    if plan.assessment.tables.is_empty() {
        return Err(ZqlError::bad_request(ApiMsg::MigrationNoTablesSelected.text()).into());
    }
    let opts = &plan.options;
    let conflict_mode: MigrationConflictMode = serde_json::from_value(
        opts.get("conflictMode")
            .filter(|v| !v.is_null())
            .cloned()
            .unwrap_or_else(|| json!("FAIL")),
    )
    .map_err(|_| ZqlError::bad_request(ApiMsg::MigrationConflictModeUnsupported.text()))?;
    let target_header = extract_production_confirmation(&h);
    let source_header = extract_source_production_confirmation(&h);
    r.options.source_production_confirmation = body["sourceProductionConfirmation"]
        .as_str()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
        .or(source_header);
    if let Some(id) = r.source_connection_id {
        let profile = s.services.store.get_connection(id)?;
        ExecutionGuard::check_production(
            &profile,
            r.options.source_production_confirmation.as_deref(),
        )?;
        s.services.engine.metadata.invalidate_connection(id).await;
    }
    r.options.production_confirmation = if r.target_connection_id.is_some() {
        body["targetProductionConfirmation"]
            .as_str()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
            .or(target_header)
    } else {
        None
    };
    if let Some(id) = r.target_connection_id {
        let profile = s.services.store.get_connection(id)?;
        ExecutionGuard::check_execution(
            &profile,
            StatementKind::Ddl,
            r.options.production_confirmation.as_deref(),
            &[],
            false,
        )?;
    }
    let fresh = s.services.ops.migration.assess(&r).await?;
    if json!(fresh.tables) != json!(plan.assessment.tables) || !fresh.ready {
        return Err(ZqlError::conflict(
            ErrorCode::StaleTableDesign,
            ApiMsg::MigrationPlanStaleOrNotReady.text(),
        )
        .into());
    }
    let actor = ctx.actor;
    let task = match (
        r.source_connection_id,
        r.source_artifact_id,
        r.target_connection_id,
    ) {
        (Some(src), None, Some(dst)) => MigrationTask::Direct(DirectMigrationRequest {
            source_connection_id: src,
            target_connection_id: dst,
            source_schema: r.source_schema,
            target_schema: r.target_schema,
            tables: r.tables,
            conflict_mode,
            options: r.options,
            actor,
        }),
        (Some(src), None, None) => MigrationTask::Export(ExportArtifactRequest {
            source_connection_id: src,
            source_schema: r.source_schema,
            tables: r.tables,
            artifact_name: opts["artifactName"].as_str().map(str::to_owned),
            storage_profile_id: opts["storageProfileId"].as_i64(),
            remote_path: opts["remotePath"].as_str().map(str::to_owned),
            options: r.options,
            actor,
        }),
        (None, Some(id), Some(dst)) => MigrationTask::Import(ImportArtifactRequest {
            artifact_id: id,
            target_connection_id: dst,
            target_schema: r.target_schema,
            tables: r.tables,
            conflict_mode,
            options: r.options,
            actor,
        }),
        _ => return Err(ZqlError::bad_request(ApiMsg::MigrationSourceInvalid.text()).into()),
    };
    if s.migration_plans.lock().await.remove(token).is_none() {
        return Err(ZqlError::conflict(
            ErrorCode::StaleTableDesign,
            ApiMsg::MigrationPlanAlreadyUsed.text(),
        )
        .into());
    }
    let job = s.services.ops.migration.submit(task).await?;
    Ok((StatusCode::ACCEPTED, Json(job_view(&job))).into_response())
}

fn job_view(j: &MigrationJobRecord) -> Value {
    let mut value = json!(j);
    if j.mode == "DIRECT" {
        value["mode"] = json!("ONLINE_DIRECT");
    }
    if let Some(obj) = value.as_object_mut() {
        obj.remove("optionsJson");
        obj.remove("assessmentJson");
    }
    value
}

pub(super) async fn cancel_migration(
    State(s): State<ServerState>,
    h: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&s, &h, true)?;
    ctx.require_authenticated()?;
    let engine = &s.services.ops.migration;
    let j = engine.get_job(id)?;
    check_migration_access(&s, &ctx, &j)?;
    if j.actor != ctx.actor {
        ctx.require_admin()?;
    }
    let requested = engine.cancel_job(id).await;
    let mut result = job_view(&engine.get_job(id)?);
    result["cancelRequested"] = json!(requested);
    Ok(Json(result))
}
pub(super) async fn job_detail(
    State(s): State<ServerState>,
    h: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&s, &h, false)?;
    ctx.require_authenticated()?;
    let engine = &s.services.ops.migration;
    let j = engine.get_job(id)?;
    check_migration_access(&s, &ctx, &j)?;
    let package = |id: Option<i64>| {
        id.and_then(|id| engine.get_artifact(id).ok())
            .map(|r| package_view(&r))
    };
    let mut detail = job_view(&j);
    detail["job"] = job_view(&j);
    detail["items"] = json!(engine.list_job_items(id)?);
    detail["sourceArtifact"] = json!(package(j.source_artifact_id));
    detail["outputArtifact"] = json!(package(j.output_artifact_id));
    Ok(Json(detail))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Page {
    connection_id: Option<i64>,
    page: Option<usize>,
    page_size: Option<usize>,
    limit: Option<usize>,
}
impl Page {
    fn view(&self, items: impl Iterator<Item = Value>) -> Json<Value> {
        let page = self.page.unwrap_or_default();
        let size = self.page_size.or(self.limit).unwrap_or(50).clamp(1, 500);
        let mut items: Vec<_> = items
            .skip(page.saturating_mul(size))
            .take(size + 1)
            .collect();
        let more = items.len() > size;
        items.truncate(size);
        Json(json!({"items":items,"page":page,"pageSize":size,"hasMore":more}))
    }
}
pub(super) async fn job_page(
    State(s): State<ServerState>,
    h: HeaderMap,
    Query(q): Query<Page>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&s, &h, false)?;
    ctx.require_authenticated()?;
    if let Some(id) = q.connection_id {
        ctx.require_permissions(&s.services.store, id, &[Perm::ViewMetadata])?;
    }
    let jobs = s.services.ops.migration.list_jobs(10000)?;
    Ok(q.view(
        jobs.iter()
            .filter(|j| {
                q.connection_id.is_none()
                    || q.connection_id == j.source_connection_id
                    || q.connection_id == j.target_connection_id
            })
            .filter(|j| can_access_migration(&s, &ctx, j))
            .map(job_view),
    ))
}
pub(super) fn package_view(item: &MigrationArtifactRecord) -> Value {
    let mut result = json!(item);
    if let Some(obj) = result.as_object_mut() {
        obj.remove("filePath");
        obj.remove("manifestJson");
    }
    result["checksumSha256"] = json!(item.checksum);
    result
}
pub(super) async fn get_migration_artifacts(
    State(s): State<ServerState>,
    h: HeaderMap,
    Query(q): Query<Page>,
) -> ApiResult<Json<Value>> {
    resolve_auth_context(&s, &h, false)?.require_admin()?;
    let all = s.services.ops.migration.list_artifacts(10000)?;
    Ok(q.view(all.iter().map(package_view)))
}
#[derive(Deserialize)]
pub(super) struct Upload {
    filename: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Remote {
    storage_profile_id: i64,
    remote_path: String,
}

fn audit_package(s: &ServerState, ctx: AuthContext, action: &str, id: i64) {
    let _ = crate::security::append_audit_with_context(
        &s.services.store,
        NewAuditEvent {
            actor: ctx.actor,
            action: action.into(),
            target: Some(format!("artifact:{id}")),
            ..Default::default()
        },
    );
}

pub(super) async fn package_upload(
    State(s): State<ServerState>,
    h: HeaderMap,
    Query(q): Query<Upload>,
    body: axum::body::Bytes,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&s, &h, true)?;
    ctx.require_admin()?;
    let item = s
        .services
        .ops
        .migration
        .register_package(q.filename, Some(body.to_vec()), None, caller(&ctx).0)
        .await?;
    audit_package(&s, ctx, "MIGRATION_ARTIFACT_UPLOAD", item.id);
    Ok(Json(package_view(&item)))
}
pub(super) async fn package_storage(
    State(s): State<ServerState>,
    h: HeaderMap,
    Json(q): Json<Remote>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&s, &h, true)?;
    ctx.require_admin()?;
    let name = q
        .remote_path
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_string();
    let item = s
        .services
        .ops
        .migration
        .register_package(
            name,
            None,
            Some((q.storage_profile_id, q.remote_path)),
            caller(&ctx).0,
        )
        .await?;
    audit_package(&s, ctx, "MIGRATION_ARTIFACT_FROM_STORAGE", item.id);
    Ok(Json(package_view(&item)))
}
pub(super) async fn package_download(
    State(s): State<ServerState>,
    h: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Response> {
    let ctx = resolve_auth_context(&s, &h, false)?;
    ctx.require_admin()?;
    let file = s.services.ops.migration.download_package(id).await?;
    audit_package(&s, ctx, "MIGRATION_ARTIFACT_DOWNLOAD", id);
    let body = axum::body::Body::from_stream(tokio_util::io::ReaderStream::new(file));
    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_owned()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"migration-{id}.zqlpkg\""),
            ),
        ],
        body,
    )
        .into_response())
}
pub(super) async fn package_delete(
    State(s): State<ServerState>,
    h: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    let ctx = resolve_auth_context(&s, &h, true)?;
    ctx.require_admin()?;
    s.services.ops.migration.remove_package(id)?;
    audit_package(&s, ctx, "MIGRATION_ARTIFACT_DELETE", id);
    Ok(StatusCode::NO_CONTENT)
}
