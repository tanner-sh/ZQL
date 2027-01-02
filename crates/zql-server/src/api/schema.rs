use super::*;
use crate::i18n::api::{
    format_confirm_full_object_name, format_invoke_routine_title, format_routine_succeeded_detail,
    format_routine_succeeded_summary,
};
use crate::mcp::parse_object_key;
use zql_core::{
    ColumnDesign, IndexDesign, SchemaObjectKind as Kind, SchemaObjectOperation as Operation,
    TableDesignRequest, ZqlResult,
};
use zql_engine::{
    MySqlTablePropertiesChange, RoutineInvokeRequest, RoutineParamInput, RoutineParamMode,
    SchemaObjectLifecycleRequest, TableLifecycleAction,
};

pub(super) fn version(value: &Value) -> String {
    format!("{:x}", Sha256::digest(value.to_string().as_bytes()))
}

fn authorize(
    state: &ServerState,
    h: &HeaderMap,
    id: i64,
    write: bool,
    perms: &[Perm],
) -> ApiResult<String> {
    let ctx = resolve_auth_context(state, h, write)?;
    ctx.require_permissions(&state.services.store, id, perms)?;
    Ok(ctx.actor)
}

fn confirm(schema: Option<&str>, name: &str, input: Option<&str>, execute: bool) -> ZqlResult<()> {
    if name.trim().is_empty() || name.contains('\0') {
        return Err(ZqlError::bad_request(
            ApiMsg::ObjectNameEmptyOrNullChar.text(),
        ));
    }
    let target = schema
        .filter(|s| !s.is_empty())
        .map_or_else(|| name.to_owned(), |s| format!("{s}.{name}"));
    if execute && input != Some(&target) {
        return Err(ZqlError::bad_request(format_confirm_full_object_name(
            &target,
        )));
    }
    Ok(())
}

fn ddl_response(sql: Vec<String>, executed: bool) -> Json<Value> {
    let message = if sql.is_empty() {
        ApiMsg::NoSchemaChangesDetected.text()
    } else if executed {
        ApiMsg::DdlExecuted.text()
    } else {
        ApiMsg::DdlGenerated.text()
    };
    Json(json!({"sql":sql,"message":message,"executed":executed,"compilationErrors":[]}))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Design {
    schema_name: Option<String>,
    table_name: String,
    confirmation: Option<String>,
    structure_version: Option<String>,
    operation: Option<String>,
    new_table_name: Option<String>,
    columns: Option<Vec<Column>>,
    indexes: Option<Vec<Index>>,
    primary_keys: Option<Vec<String>>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Column {
    name: String,
    #[serde(rename = "type", alias = "typeName")]
    ty: String,
    size: Option<u32>,
    original_name: Option<String>,
    nullable: bool,
    default_value: Option<String>,
    deleted: bool,
    remarks: Option<String>,
    identity: Option<bool>,
    primary_key: bool,
}
#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Index {
    name: String,
    original_name: Option<String>,
    columns: Vec<String>,
    unique: bool,
    deleted: bool,
}

fn valid_type(ty: &str) -> bool {
    let (name, args) = ty
        .split_once('(')
        .map_or((ty, None), |(name, args)| (name, Some(args)));
    !name.trim().is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | ' '))
        && args.is_none_or(|a| {
            a.strip_suffix(')').is_some_and(|v| {
                v.split(',').count() <= 2 && v.split(',').all(|n| n.trim().parse::<u32>().is_ok())
            })
        })
}
fn valid_default(value: &str) -> bool {
    let v = value.trim();
    v.is_empty()
        || v.parse::<f64>().is_ok_and(f64::is_finite)
        || matches!(
            v.to_ascii_uppercase().as_str(),
            "NULL"
                | "TRUE"
                | "FALSE"
                | "CURRENT_TIMESTAMP"
                | "CURRENT_TIMESTAMP()"
                | "CURRENT_DATE"
                | "CURRENT_TIME"
                | "NOW()"
        )
        || v.strip_prefix('\'')
            .and_then(|s| s.strip_suffix('\''))
            .is_some_and(|s| !s.replace("''", "").contains(['\'', '\\', '\0']))
}
impl Design {
    fn into_request(self, h: &HeaderMap) -> ZqlResult<TableDesignRequest> {
        let keys = self.primary_keys.unwrap_or_default();
        let mut columns = Vec::new();
        for c in self
            .columns
            .unwrap_or_default()
            .into_iter()
            .filter(|c| !c.deleted)
        {
            let mut ty = c.ty.trim().to_uppercase();
            if c.name.trim().is_empty()
                || !valid_type(&ty)
                || c.default_value
                    .as_deref()
                    .is_some_and(|v| !valid_default(v))
                || c.remarks
                    .as_deref()
                    .is_some_and(|v| v.contains(['\\', '\0']))
            {
                return Err(ZqlError::bad_request(ApiMsg::ColumnDesignInvalid.text()));
            }
            if let Some(size) = c.size.filter(|n| *n > 0)
                && matches!(
                    ty.as_str(),
                    "CHAR"
                        | "VARCHAR"
                        | "NCHAR"
                        | "NVARCHAR"
                        | "VARCHAR2"
                        | "BINARY"
                        | "VARBINARY"
                        | "DECIMAL"
                        | "NUMERIC"
                )
            {
                ty = format!("{ty}({size})");
            }
            columns.push(ColumnDesign {
                primary_key: c.primary_key || keys.contains(&c.name),
                name: c.name,
                original_name: c.original_name,
                type_name: ty,
                nullable: c.nullable,
                default_value: c.default_value,
                auto_increment: c.identity.unwrap_or(false),
                remarks: c.remarks,
            });
        }
        let indexes: Vec<_> = self
            .indexes
            .unwrap_or_default()
            .into_iter()
            .filter(|i| !i.deleted)
            .map(|i| IndexDesign {
                name: i.name,
                original_name: i.original_name,
                columns: i.columns,
                unique: i.unique,
            })
            .collect();
        if columns.is_empty()
            || indexes
                .iter()
                .any(|i| i.name.is_empty() || i.columns.is_empty())
            || keys
                .iter()
                .chain(indexes.iter().flat_map(|i| &i.columns))
                .any(|name| !columns.iter().any(|c| c.name == *name))
        {
            return Err(ZqlError::bad_request(ApiMsg::CheckColumnsPkIndexes.text()));
        }
        Ok(TableDesignRequest {
            schema_name: self.schema_name,
            table_name: self.table_name,
            columns,
            indexes,
            expected_structure_version: self.structure_version,
            production_confirmation: extract_production_confirmation(h),
        })
    }
}

pub(super) async fn change_design<const EXEC: bool>(
    State(s): State<ServerState>,
    h: HeaderMap,
    Path(id): Path<i64>,
    Json(d): Json<Design>,
) -> ApiResult<Json<Value>> {
    let actor = authorize(&s, &h, id, true, &[Perm::Ddl])?;
    confirm(
        d.schema_name.as_deref(),
        &d.table_name,
        d.confirmation.as_deref(),
        EXEC,
    )?;
    let md = &s.services.engine.metadata;
    md.invalidate_connection(id).await;
    let current = md
        .object_detail(id, d.schema_name.as_deref(), &d.table_name)
        .await?;
    if d.structure_version.as_deref() != Some(current.structure_version.as_str())
        || current.structure_version.is_empty()
    {
        return Err(ZqlError::conflict(
            ErrorCode::StaleTableDesign,
            ApiMsg::TableStructureChangedRefresh.text(),
        )
        .into());
    }
    // 方言层会删除未提供的列和索引，接口只接受显式删除。
    if current.columns.iter().any(|old| {
        !d.columns.iter().flatten().any(|c| {
            c.original_name
                .as_ref()
                .unwrap_or(&c.name)
                .eq_ignore_ascii_case(&old.name)
        })
    }) || current
        .indexes
        .iter()
        .filter(|i| !i.primary_key_backing)
        .any(|old| {
            !d.indexes.iter().flatten().any(|i| {
                i.original_name
                    .as_ref()
                    .unwrap_or(&i.name)
                    .eq_ignore_ascii_case(&old.name)
            })
        })
    {
        return Err(
            ZqlError::bad_request(ApiMsg::DesignMissingExistingColumnsOrIndexes.text()).into(),
        );
    }
    let req = d.into_request(&h)?;
    let service = &s.services.engine.design;
    let result = if EXEC {
        service.execute_design(id, &req, &actor).await?
    } else {
        service.preview_design(id, &req).await?
    };
    Ok(ddl_response(result.statements, EXEC))
}

pub(super) async fn table_lifecycle<const EXEC: bool>(
    State(s): State<ServerState>,
    h: HeaderMap,
    Path(id): Path<i64>,
    Json(d): Json<Design>,
) -> ApiResult<Json<Value>> {
    let actor = authorize(&s, &h, id, true, &[Perm::Ddl])?;
    confirm(
        d.schema_name.as_deref(),
        &d.table_name,
        d.confirmation.as_deref(),
        EXEC,
    )?;
    let op = d.operation.as_deref().unwrap_or("").to_ascii_uppercase();
    if matches!(op.as_str(), "DROP" | "RENAME") {
        let md = &s.services.engine.metadata;
        md.invalidate_connection(id).await;
        let current = md
            .object_detail(id, d.schema_name.as_deref(), &d.table_name)
            .await?;
        if d.structure_version
            .as_deref()
            .is_none_or(|v| v.is_empty() || v != current.structure_version)
        {
            return Err(ZqlError::conflict(
                ErrorCode::StaleTableDesign,
                ApiMsg::TableStructureChangedRefresh.text(),
            )
            .into());
        }
    }
    let action = match op.as_str() {
        "CREATE" => TableLifecycleAction::Create {
            design: d.into_request(&h)?,
        },
        "DROP" => TableLifecycleAction::Drop {
            schema_name: d.schema_name,
            table_name: d.table_name,
        },
        "RENAME" => TableLifecycleAction::Rename {
            schema_name: d.schema_name,
            table_name: d.table_name,
            new_table_name: d
                .new_table_name
                .filter(|n| !n.trim().is_empty())
                .ok_or_else(|| ZqlError::bad_request(ApiMsg::NewTableNameRequired.text()))?,
        },
        _ => return Err(ZqlError::bad_request(ApiMsg::UnsupportedTableOperation.text()).into()),
    };
    let service = &s.services.engine.design;
    let result = if EXEC {
        service
            .execute_lifecycle(
                id,
                &action,
                extract_production_confirmation(&h).as_deref(),
                &actor,
            )
            .await?
    } else {
        service.preview_lifecycle(id, &action).await?
    };
    Ok(ddl_response(result.statements, EXEC))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Properties {
    schema_name: Option<String>,
    table_name: String,
    engine: Option<String>,
    #[serde(alias = "charset")]
    character_set: Option<String>,
    collation: Option<String>,
    auto_increment: Option<Value>,
    table_comment: Option<String>,
    version: Option<String>,
    confirmation: Option<String>,
}
pub(super) async fn change_properties<const EXEC: bool>(
    State(s): State<ServerState>,
    h: HeaderMap,
    Path(id): Path<i64>,
    Json(d): Json<Properties>,
) -> ApiResult<Json<Value>> {
    let actor = authorize(&s, &h, id, true, &[Perm::Ddl])?;
    confirm(
        d.schema_name.as_deref(),
        &d.table_name,
        d.confirmation.as_deref(),
        EXEC,
    )?;
    if let Some(expected) = d.version {
        let current = s
            .services
            .engine
            .metadata
            .inspect_mysql_table_properties(id, d.schema_name.as_deref(), &d.table_name)
            .await?;
        if expected != version(&json!(current)) {
            return Err(ZqlError::conflict(
                ErrorCode::StaleTableDesign,
                ApiMsg::TablePropertiesChangedRefresh.text(),
            )
            .into());
        }
    }
    let auto_increment = d
        .auto_increment
        .filter(|v| v != "")
        .map(|v| {
            v.as_i64()
                .or_else(|| v.as_str()?.parse().ok())
                .ok_or_else(|| ZqlError::bad_request(ApiMsg::AutoIncrementInvalid.text()))
        })
        .transpose()?;
    let change = MySqlTablePropertiesChange {
        schema_name: d.schema_name,
        table_name: d.table_name,
        engine: d.engine,
        charset: d.character_set,
        collation: d.collation,
        auto_increment,
        table_comment: d.table_comment,
        production_confirmation: extract_production_confirmation(&h),
    };
    let service = &s.services.engine.design;
    let result = if EXEC {
        service
            .execute_mysql_properties(id, &change, &actor)
            .await?
    } else {
        service.preview_mysql_properties(id, &change)?
    };
    Ok(ddl_response(result.statements, EXEC))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ObjectQuery {
    schema_name: Option<String>,
    keyword: Option<String>,
    kind: Option<Kind>,
    object_name: Option<String>,
    object_key: Option<String>,
    page: Option<usize>,
    page_size: Option<usize>,
    status: Option<String>,
}
impl ObjectQuery {
    fn kind(&self) -> ZqlResult<Kind> {
        self.kind
            .ok_or_else(|| ZqlError::bad_request(ApiMsg::ObjectKindRequired.text()))
    }
}

pub(super) async fn schema_objects(
    State(s): State<ServerState>,
    h: HeaderMap,
    Path(id): Path<i64>,
    Query(q): Query<ObjectQuery>,
) -> ApiResult<Json<Value>> {
    authorize(&s, &h, id, false, &[Perm::ViewMetadata])?;
    let all = s
        .services
        .engine
        .schema_objects
        .list(
            id,
            q.kind()?,
            q.schema_name.as_deref(),
            q.keyword.as_deref(),
            q.status.as_deref(),
        )
        .await?;
    let total = all.len();
    let page = q.page.unwrap_or(0);
    let size = q.page_size.unwrap_or(50).clamp(1, 500);
    let start = page.saturating_mul(size);
    let items: Vec<_> = all
        .into_iter()
        .skip(start)
        .take(size)
        .map(|o| {
            let mut v = json!(o);
            v["displayName"] = json!(o.name);
            v
        })
        .collect();
    Ok(Json(
        json!({"items":items,"total":total,"totalExact":total<2000,"page":page,"pageSize":size,"hasMore":start.saturating_add(size)<total,"cacheHit":false,"cachedAt":Utc::now()}),
    ))
}

async fn load_object(
    s: &ServerState,
    id: i64,
    key: &str,
) -> ZqlResult<zql_engine::SchemaObjectDetail> {
    let (kind, schema, name) = parse_object_key(key)?;
    let detail = s
        .services
        .engine
        .schema_objects
        .detail(id, kind, schema.as_deref(), &name)
        .await?;
    if detail.source.is_empty() {
        return Err(ZqlError::bad_request(
            ApiMsg::ObjectNotFoundOrNoSource.text(),
        ));
    }
    Ok(detail)
}
pub(super) async fn object_detail(
    State(s): State<ServerState>,
    h: HeaderMap,
    Path(id): Path<i64>,
    Query(q): Query<ObjectQuery>,
) -> ApiResult<Json<Value>> {
    authorize(&s, &h, id, false, &[Perm::ViewMetadata])?;
    let key = q.object_key.as_deref().unwrap_or_default();
    let d = load_object(&s, id, key).await?;
    let operations: Vec<Value> = if !d.operations.is_empty() {
        d.operations.iter().map(|op| json!(op)).collect()
    } else {
        let mut ops = vec![json!("DROP")];
        if matches!(d.kind, Kind::Procedure | Kind::Function) {
            ops.push(json!("INVOKE"));
        }
        ops
    };
    let deps: Vec<_> = d
        .dependencies
        .iter()
        .map(|name| json!({"name":name}))
        .collect();
    Ok(Json(json!({
        "object": {
            "kind": d.kind,
            "objectKey": key,
            "schemaName": d.schema_name,
            "name": d.name,
            "displayName": d.name,
            "targetTable": d.target_table,
        },
        "source": d.source,
        "sourceAvailable": true,
        "structureVersion": version(&json!(d.source)),
        "parameters": d.parameters,
        "targetTable": d.target_table,
        "dependencies": deps,
        "dependenciesAvailable": !deps.is_empty(),
        "operations": operations,
        "properties": {},
        "compilationErrors": d.compilation_errors
    })))
}
pub(super) async fn object_template(
    State(s): State<ServerState>,
    h: HeaderMap,
    Path(id): Path<i64>,
    Query(q): Query<ObjectQuery>,
) -> ApiResult<Json<Value>> {
    authorize(&s, &h, id, false, &[Perm::Ddl])?;
    let name = q.object_name.as_deref().unwrap_or_default();
    confirm(None, name, None, false)?;
    let source =
        s.services
            .engine
            .schema_objects
            .template(id, q.kind()?, q.schema_name.as_deref(), name)?;
    Ok(Json(
        json!({"kind":q.kind,"schemaName":q.schema_name,"objectName":name,"source":source}),
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Definition {
    schema_name: Option<String>,
    object_name: String,
    object_key: Option<String>,
    kind: Kind,
    operation: Operation,
    source: Option<String>,
    structure_version: Option<String>,
    confirmation: Option<String>,
    #[serde(default)]
    target_table: Option<String>,
}
fn validate_source(d: &Definition, db: DbType) -> ZqlResult<()> {
    let sql = d.source.as_deref().unwrap_or_default().trim();
    let mut words = sql.split_whitespace();
    let mut take = || words.next().unwrap_or_default().to_ascii_uppercase();
    let create = take() == "CREATE";
    let mut kind = take();
    if kind == "OR" && take() == "REPLACE" {
        kind = take();
    }
    if kind == "MATERIALIZED" && take() == "VIEW" {
        kind = "MATERIALIZED_VIEW".into();
    }
    let full = take();
    let name = full
        .split('(')
        .next()
        .unwrap_or_default()
        .replace(['"', '`', '[', ']'], "");
    let target = d
        .schema_name
        .as_ref()
        .filter(|v| !v.is_empty())
        .map_or_else(
            || d.object_name.clone(),
            |schema| format!("{schema}.{}", d.object_name),
        );
    if !create
        || json!(d.kind) != kind
        || !name.eq_ignore_ascii_case(&target)
        || SqlSplitter::split(sql, db, None).len() != 1
        || sql.contains("/*!")
    {
        return Err(ZqlError::bad_request(
            ApiMsg::SingleMatchingCreateDefRequired.text(),
        ));
    }
    Ok(())
}
pub(super) async fn object_lifecycle<const EXEC: bool>(
    State(s): State<ServerState>,
    h: HeaderMap,
    Path(id): Path<i64>,
    Json(d): Json<Definition>,
) -> ApiResult<Json<Value>> {
    let actor = authorize(&s, &h, id, true, &[Perm::Ddl])?;
    confirm(
        d.schema_name.as_deref(),
        &d.object_name,
        d.confirmation.as_deref(),
        EXEC,
    )?;
    if matches!(d.operation, Operation::Create | Operation::Replace) {
        validate_source(&d, s.services.store.get_connection(id)?.db_type)?;
    }
    let mut loaded_target_table: Option<String> = None;
    if d.operation != Operation::Create {
        let key = d
            .object_key
            .as_deref()
            .ok_or_else(|| ZqlError::bad_request(ApiMsg::OriginalObjectKeyRequired.text()))?;
        let current = load_object(&s, id, key).await?;
        if current.kind != d.kind
            || current.schema_name != d.schema_name
            || current.name != d.object_name
            || d.structure_version.as_deref()
                != Some(zql_core::schema_object_structure_version(&current.source).as_str())
        {
            return Err(ZqlError::conflict(
                ErrorCode::StaleTableDesign,
                ApiMsg::ObjectIdentityOrVersionMismatch.text(),
            )
            .into());
        }
        loaded_target_table = current.target_table;
    }
    let resolved_target_table = d
        .target_table
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or(loaded_target_table);
    let req = SchemaObjectLifecycleRequest {
        kind: d.kind,
        operation: d.operation,
        schema_name: d.schema_name,
        name: d.object_name,
        ddl: d.source,
        production_confirmation: extract_production_confirmation(&h),
    };
    let service = &s.services.engine.schema_objects;
    let result = if EXEC {
        service
            .execute_lifecycle_for_table(id, &req, resolved_target_table.as_deref(), &actor)
            .await?
    } else {
        service.preview_lifecycle_for_table(id, &req, resolved_target_table.as_deref())?
    };
    let mut response = ddl_response(result.statements, EXEC);
    response.0["compilationErrors"] = json!(result.compilation_errors);
    Ok(response)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Invoke {
    object_key: String,
    structure_version: String,
    execution_id: Option<String>,
    arguments: Option<Vec<Argument>>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Argument {
    position: u32,
    name: Option<String>,
    value: Option<String>,
    #[serde(default)]
    null_value: bool,
    mode: Option<RoutineParamMode>,
}

pub(super) async fn invoke_routine<const BACKGROUND: bool>(
    State(s): State<ServerState>,
    h: HeaderMap,
    Path(id): Path<i64>,
    Json(d): Json<Invoke>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&s, &h, true)?;
    ctx.require_permissions(&s.services.store, id, &[Perm::DataWrite])?;
    let actor = ctx.actor.clone();
    let profile = s.services.store.get_connection(id)?;
    let prod = extract_production_confirmation(&h);
    ExecutionGuard::check_execution(&profile, StatementKind::Unknown, prod.as_deref(), &[], true)?;
    let current = load_object(&s, id, &d.object_key).await?;
    if !matches!(current.kind, Kind::Procedure | Kind::Function) {
        return Err(ZqlError::bad_request(ApiMsg::OnlyFunctionOrProcedureInvocable.text()).into());
    }
    if d.structure_version != version(&json!(current.source)) {
        return Err(ZqlError::conflict(
            ErrorCode::StaleTableDesign,
            ApiMsg::RoutineChangedRefresh.text(),
        )
        .into());
    }
    let mut args = d.arguments.unwrap_or_default();
    args.sort_by_key(|a| a.position);
    if args.len() > 256 || args.windows(2).any(|w| w[0].position == w[1].position) {
        return Err(ZqlError::bad_request(ApiMsg::RoutineArgsInvalid.text()).into());
    }
    let params = args
        .into_iter()
        .map(|a| RoutineParamInput {
            name: a.name.unwrap_or_else(|| format!("p{}", a.position)),
            mode: a.mode.unwrap_or(RoutineParamMode::In),
            value: if a.null_value {
                CellValue::Null
            } else {
                CellValue::from(a.value.unwrap_or_default())
            },
        })
        .collect();
    let exec_id = Uuid::new_v4().to_string();
    let fg_scoped_exec_id = d.execution_id.as_deref().map(|v| ctx.execution_key(v));
    let req = RoutineInvokeRequest {
        connection_id: id,
        kind: current.kind,
        schema_name: current.schema_name,
        name: current.name,
        params,
        execution_id: if BACKGROUND {
            Some(exec_id.clone())
        } else {
            fg_scoped_exec_id.clone()
        },
        // 后台例程调用取消 60s 前台超时限制，使用后台长语句超时（3600s）
        timeout_secs: if BACKGROUND { Some(3600) } else { None },
        production_confirmation: prod,
        actor: Some(actor.clone()),
    };
    if !BACKGROUND {
        let _exec_guard = s.track_execution(fg_scoped_exec_id.as_deref(), id, &actor);
        let r = s.services.engine.routines.invoke(&req).await?;
        let out: Vec<_> = r
            .out_params
            .iter()
            .map(|(n, v)| json!({"name":n,"value":v}))
            .collect();
        let results: Vec<_> = r
            .result_sets
            .iter()
            .map(|v| json!({"kind":"RESULT_SET","result":v}))
            .collect();
        return Ok(Json(json!({
            "status": "SUCCESS",
            "elapsedMs": r.elapsed_ms,
            "returnValue": r.return_value,
            "outParameters": out,
            "results": results,
            "messages": r.output_lines,
            "warnings": r.warnings,
            "truncated": r.result_sets.iter().any(|v| v.has_more)
        })));
    }
    let invoke_title = format_invoke_routine_title(&req.name);
    let op_id = format!("routine:{exec_id}");
    let guard = s
        .services
        .ops
        .coordinator
        .register_guarded(
            &op_id,
            OperationKind::SqlFile,
            Some(id),
            invoke_title.clone(),
            1,
        )
        .await?;
    let now = Utc::now().to_rfc3339();
    let mut rec = s
        .services
        .store
        .create_sql_file_execution(&SqlFileExecutionRecord {
            connection_id: id,
            connection_name: profile.name,
            target_db_type: profile.db_type.code().into(),
            file_name: invoke_title,
            status: "RUNNING".into(),
            phase: Some("EXECUTING".into()),
            actor,
            statement_total: 1,
            started_at: Some(now.clone()),
            created_at: now,
            ..Default::default()
        })?;
    let _ = s.services.store.create_sql_command_job(rec.id, "STOP");
    if let Ok(mut ids) = s.script_op_ids.write() {
        ids.insert(rec.id, op_id);
    }
    let resp = json!(ScriptTaskResponse::from(&rec));
    let req_locale = current_locale();
    tokio::spawn(with_locale_async(req_locale, async move {
        let cancel = guard.cancel_token();
        let invoke = s.services.engine.routines.invoke(&req);
        tokio::pin!(invoke);
        let result = tokio::select! {
            result = &mut invoke => result,
            _ = cancel.cancelled() => {
                s.services.engine.executions.cancel(&exec_id).await;
                invoke.await
            }
        };
        match result {
            Ok(resp) => {
                let elapsed = Some(resp.elapsed_ms as i64);
                if let Some(ref rv) = resp.return_value {
                    let _ = s.services.store.append_sql_command_log(
                        rec.id,
                        "RETURN",
                        Some(1),
                        None,
                        None,
                        elapsed,
                        &format!("RETURN_VALUE: {}", json!(rv)),
                    );
                }
                if !resp.out_params.is_empty() {
                    let out_json: Vec<Value> = resp
                        .out_params
                        .iter()
                        .map(|(n, v)| json!({"name": n, "value": v}))
                        .collect();
                    let _ = s.services.store.append_sql_command_log(
                        rec.id,
                        "OUT_PARAMS",
                        Some(1),
                        None,
                        None,
                        elapsed,
                        &format!("OUT_PARAMS: {}", json!(out_json)),
                    );
                }
                for (idx, rs) in resp.result_sets.iter().enumerate() {
                    let _ = s.services.store.append_sql_command_log(
                        rec.id,
                        "RESULT_SET",
                        Some((idx + 1) as i64),
                        None,
                        None,
                        Some(rs.elapsed_ms as i64),
                        &format!(
                            "RESULT_SET #{}: {}",
                            idx + 1,
                            json!({
                                "columns": rs.columns,
                                "rows": rs.rows,
                                "affectedRows": rs.affected_rows,
                                "hasMore": rs.has_more,
                            })
                        ),
                    );
                }
                for line in &resp.output_lines {
                    let _ = s.services.store.append_sql_command_log(
                        rec.id,
                        "OUTPUT",
                        Some(1),
                        None,
                        None,
                        None,
                        line,
                    );
                }
                for warn in &resp.warnings {
                    let _ = s.services.store.append_sql_command_log(
                        rec.id,
                        "WARN",
                        Some(1),
                        None,
                        None,
                        None,
                        warn,
                    );
                }
                let _ = s.services.store.append_sql_command_log(
                    rec.id,
                    "SUCCESS",
                    Some(1),
                    None,
                    None,
                    elapsed,
                    &format_routine_succeeded_detail(
                        &req.name,
                        resp.elapsed_ms,
                        resp.result_sets.len(),
                        resp.output_lines.len(),
                        resp.warnings.len(),
                    ),
                );
                rec.status = "SUCCESS".into();
                rec.statement_done = 1;
                rec.message = Some(format_routine_succeeded_summary(&req.name, resp.elapsed_ms));
            }
            Err(err) => {
                let _ = s.services.store.append_sql_command_log(
                    rec.id,
                    "ERROR",
                    Some(1),
                    None,
                    None,
                    None,
                    &err.message,
                );
                rec.status = if cancel.is_cancelled() {
                    "CANCELLED"
                } else {
                    "FAILED"
                }
                .into();
                rec.message = Some(err.message);
            }
        }
        rec.phase = Some(rec.status.clone());
        rec.finished_at = Some(Utc::now().to_rfc3339());
        let _ = s.services.store.update_sql_file_execution(&rec);
        if let Ok(mut ids) = s.script_op_ids.write() {
            ids.remove(&rec.id);
        }
        guard.finish();
    }));
    Ok(Json(resp))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Export {
    schema_name: Option<String>,
    objects: Vec<Selected>,
    strip_definer: Option<bool>,
}
#[derive(Deserialize)]
struct Selected {
    kind: String,
    name: String,
}
pub(super) async fn export_candidates(
    State(s): State<ServerState>,
    h: HeaderMap,
    Path(id): Path<i64>,
    Query(q): Query<ObjectQuery>,
) -> ApiResult<Json<Value>> {
    authorize(&s, &h, id, false, &[Perm::ViewMetadata, Perm::Ddl])?;
    let all = s
        .services
        .engine
        .metadata
        .list_all_objects(id, q.schema_name.as_deref())
        .await?;
    let keyword = q.keyword.unwrap_or_default().to_lowercase();
    let objects:Vec<_>=all.into_iter().filter(|o|matches!(o.object_type.to_ascii_uppercase().as_str(),"TABLE"|"VIEW")&&o.name.to_lowercase().contains(&keyword)).map(|o|json!({"kind":o.object_type.to_ascii_uppercase(),"name":o.name,"displayName":o.name,"objectKey":format!("{}:{}:{}",o.object_type,o.schema_name.unwrap_or_default(),o.name)})).collect();
    Ok(Json(
        json!({"schemaName":q.schema_name,"objects":objects,"truncated":false,"warnings":[],"kinds":["TABLE","VIEW"],"truncatedKinds":[]}),
    ))
}
pub(super) async fn export_schema(
    State(s): State<ServerState>,
    h: HeaderMap,
    Path(id): Path<i64>,
    Json(d): Json<Export>,
) -> ApiResult<Json<Value>> {
    let actor = authorize(&s, &h, id, true, &[Perm::ViewMetadata, Perm::Ddl])?;
    if !(1..=500).contains(&d.objects.len()) {
        return Err(ZqlError::bad_request(ApiMsg::SchemaExportCountRangeInvalid.text()).into());
    }
    let all = s
        .services
        .engine
        .metadata
        .list_all_objects(id, d.schema_name.as_deref())
        .await?;
    let mut names = vec![];
    for obj in d.objects {
        if !matches!(obj.kind.as_str(), "TABLE" | "VIEW")
            || !all
                .iter()
                .any(|o| o.name == obj.name && o.object_type.eq_ignore_ascii_case(&obj.kind))
        {
            return Err(ZqlError::bad_request(ApiMsg::SchemaExportObjectInvalid.text()).into());
        }
        names.push(obj.name);
    }
    let mut result = s
        .services
        .ops
        .schema_export
        .export_schema_ddl(id, d.schema_name.as_deref(), Some(&names), &actor)
        .await?;
    if d.strip_definer.unwrap_or(true) && result.script.to_ascii_uppercase().contains("DEFINER=") {
        result
            .warnings
            .push(ApiMsg::SchemaExportDefinerWarning.text().into());
    }
    Ok(Json(json!(result)))
}
