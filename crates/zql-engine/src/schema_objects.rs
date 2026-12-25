use crate::i18n::ops::{
    OpsMsg, format_db_unsupported_create_object, format_db_unsupported_object_kind,
    format_db_unsupported_object_source,
};
use crate::metadata::MetadataCacheService;
use crate::pool::PoolRegistry;
use zql_core::{
    CellValue, CompilationError, ErrorCode, ExecutionGuard, RoutineParameterMeta,
    RoutineParameterMode, SchemaObjectKind, SchemaObjectOperation, StatementKind, ZqlError,
    ZqlResult,
};
use zql_dialects::DialectRegistry;
use zql_store::{NewAuditEvent, Store};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SchemaObjectSummary {
    pub kind: SchemaObjectKind,
    pub schema_name: Option<String>,
    pub name: String,
    pub status: String,
    pub object_key: String,
    /// Optional object subtype / parent table name (for triggers, column 4 of `list_sql`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtype: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SchemaObjectDetail {
    pub kind: SchemaObjectKind,
    pub schema_name: Option<String>,
    pub name: String,
    pub source: String,
    pub compilation_errors: Vec<CompilationError>,
    pub dependencies: Vec<String>,
    #[serde(default)]
    pub parameters: Vec<RoutineParameterMeta>,
    #[serde(default)]
    pub operations: Vec<SchemaObjectOperation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_table: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SchemaObjectLifecycleRequest {
    pub kind: SchemaObjectKind,
    pub operation: SchemaObjectOperation,
    pub schema_name: Option<String>,
    pub name: String,
    pub ddl: Option<String>,
    pub production_confirmation: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SchemaObjectLifecycleResponse {
    pub statements: Vec<String>,
    pub executed: bool,
    pub compilation_errors: Vec<CompilationError>,
}

pub struct SchemaObjectService {
    store: Arc<Store>,
    pools: Arc<PoolRegistry>,
    dialects: Arc<DialectRegistry>,
    metadata: Arc<MetadataCacheService>,
}

impl SchemaObjectService {
    pub fn new(
        store: Arc<Store>,
        pools: Arc<PoolRegistry>,
        dialects: Arc<DialectRegistry>,
        metadata: Arc<MetadataCacheService>,
    ) -> Self {
        Self {
            store,
            pools,
            dialects,
            metadata,
        }
    }

    pub async fn list(
        &self,
        connection_id: i64,
        kind: SchemaObjectKind,
        schema: Option<&str>,
        keyword: Option<&str>,
        status_filter: Option<&str>,
    ) -> ZqlResult<Vec<SchemaObjectSummary>> {
        let profile = self.store.get_connection(connection_id)?;
        let dialect = self.dialects.dialect_for(profile.db_type, &profile.jdbc_url);
        let list_sql = dialect.schema_objects().list_sql(kind).ok_or_else(|| {
            ZqlError::new(
                400,
                ErrorCode::SchemaObjectKindUnsupported,
                format_db_unsupported_object_kind(profile.db_type, kind),
            )
        })?;

        let params = if list_sql.contains('?') || list_sql.contains("$1") || list_sql.contains("@P1") {
            vec![schema.map(|s| CellValue::String(s.to_string())).unwrap_or(CellValue::Null)]
        } else {
            vec![]
        };

        let pooled = self.pools.borrow(connection_id).await?;
        self.pools.ensure_current(&profile)?;
        let raw = pooled
            .session()
            .execute_query(list_sql, &params, 2000, 30, CancellationToken::new())
            .await?;

        let kw = keyword.unwrap_or("").trim().to_lowercase();
        let st_filter = status_filter.map(|s| s.trim().to_ascii_uppercase());

        let mut items = Vec::new();
        for row in raw.rows {
            let s_name = row.first().filter(|v| !v.is_null()).map(|v| v.as_display_string());
            let name = match row.get(1) {
                Some(v) if !v.is_null() => v.as_display_string(),
                _ => continue,
            };
            let status = row
                .get(2)
                .filter(|v| !v.is_null())
                .map(|v| v.as_display_string())
                .unwrap_or_else(|| "VALID".into());
            let subtype = row
                .get(3)
                .filter(|v| !v.is_null())
                .map(|v| v.as_display_string().trim().to_string())
                .filter(|s| !s.is_empty());

            if !kw.is_empty() && !name.to_lowercase().contains(&kw) {
                continue;
            }
            if let Some(ref sf) = st_filter
                && !sf.is_empty() && !status.eq_ignore_ascii_case(sf) {
                    continue;
                }
            let object_key = format!(
                "{:?}:{}:{}",
                kind,
                s_name.as_deref().unwrap_or(""),
                name
            );
            items.push(SchemaObjectSummary {
                kind,
                schema_name: s_name,
                name,
                status,
                object_key,
                subtype,
            });
        }
        Ok(items)
    }

    /// List all supported non-table schema objects (`VIEW`, `MATERIALIZED_VIEW`, `SEQUENCE`,
    /// `TRIGGER`, `PROCEDURE`, `FUNCTION`) for the active connection and schema using a single
    /// borrowed session. Kinds unsupported by the dialect or failing due to missing privileges are
    /// skipped so explorer auto-loading never blocks table browsing.
    pub async fn list_all_supported(
        &self,
        connection_id: i64,
        schema: Option<&str>,
        keyword: Option<&str>,
    ) -> ZqlResult<Vec<SchemaObjectSummary>> {
        let profile = self.store.get_connection(connection_id)?;
        let dialect = self.dialects.dialect_for(profile.db_type, &profile.jdbc_url);
        let kinds = [
            SchemaObjectKind::View,
            SchemaObjectKind::MaterializedView,
            SchemaObjectKind::Sequence,
            SchemaObjectKind::Trigger,
            SchemaObjectKind::Procedure,
            SchemaObjectKind::Function,
        ];
        let supported: Vec<(SchemaObjectKind, &'static str)> = kinds
            .into_iter()
            .filter_map(|k| dialect.schema_objects().list_sql(k).map(|sql| (k, sql)))
            .collect();
        if supported.is_empty() {
            return Ok(Vec::new());
        }

        let pooled = self.pools.borrow(connection_id).await?;
        self.pools.ensure_current(&profile)?;
        let kw = keyword.unwrap_or("").trim().to_lowercase();
        let mut all = Vec::new();
        for (kind, list_sql) in supported {
            let params = if list_sql.contains('?')
                || list_sql.contains("$1")
                || list_sql.contains("@P1")
            {
                vec![schema.map(|s| CellValue::String(s.to_string())).unwrap_or(CellValue::Null)]
            } else {
                vec![]
            };
            let raw = match pooled
                .session()
                .execute_query(list_sql, &params, 2000, 30, CancellationToken::new())
                .await
            {
                Ok(r) => r,
                Err(err) => {
                    tracing::debug!(
                        connection_id,
                        kind = ?kind,
                        error = %err.message,
                        "skipping schema object kind during explorer auto-load"
                    );
                    continue;
                }
            };
            for row in raw.rows {
                let s_name = row
                    .first()
                    .filter(|v| !v.is_null())
                    .map(|v| v.as_display_string());
                let name = match row.get(1) {
                    Some(v) if !v.is_null() => v.as_display_string(),
                    _ => continue,
                };
                let status = row
                    .get(2)
                    .filter(|v| !v.is_null())
                    .map(|v| v.as_display_string())
                    .unwrap_or_else(|| "VALID".into());
                let subtype = row
                    .get(3)
                    .filter(|v| !v.is_null())
                    .map(|v| v.as_display_string().trim().to_string())
                    .filter(|s| !s.is_empty());
                if !kw.is_empty() && !name.to_lowercase().contains(&kw) {
                    continue;
                }
                let object_key =
                    format!("{:?}:{}:{}", kind, s_name.as_deref().unwrap_or(""), name);
                all.push(SchemaObjectSummary {
                    kind,
                    schema_name: s_name,
                    name,
                    status,
                    object_key,
                    subtype,
                });
            }
        }
        Ok(all)
    }

    /// Alias of [`Self::detail`] for callers preferring `get_detail`.
    pub async fn get_detail(
        &self,
        connection_id: i64,
        kind: SchemaObjectKind,
        schema: Option<&str>,
        name: &str,
    ) -> ZqlResult<SchemaObjectDetail> {
        self.detail(connection_id, kind, schema, name).await
    }

    /// Introspect routine parameter metadata via external Agent `session.inspect_routine_parameters`
    /// first, falling back to dialect dictionary SQL (`SchemaObjectSql::routine_parameters_sql`).
    pub async fn inspect_routine_parameters(
        &self,
        connection_id: i64,
        kind: SchemaObjectKind,
        schema: Option<&str>,
        name: &str,
    ) -> ZqlResult<Vec<RoutineParameterMeta>> {
        if !matches!(kind, SchemaObjectKind::Procedure | SchemaObjectKind::Function) {
            return Ok(Vec::new());
        }
        let profile = self.store.get_connection(connection_id)?;
        let dialect = self.dialects.dialect_for(profile.db_type, &profile.jdbc_url);
        let pooled = self.pools.borrow(connection_id).await?;
        self.pools.ensure_current(&profile)?;
        introspect_routine_params_on_session(
            pooled.session(),
            dialect.as_ref(),
            kind,
            schema,
            name,
        )
        .await
    }

    pub async fn detail(
        &self,
        connection_id: i64,
        kind: SchemaObjectKind,
        schema: Option<&str>,
        name: &str,
    ) -> ZqlResult<SchemaObjectDetail> {
        let profile = self.store.get_connection(connection_id)?;
        let dialect = self.dialects.dialect_for(profile.db_type, &profile.jdbc_url);
        let detail_sql = dialect.schema_objects().detail_sql(kind).ok_or_else(|| {
            ZqlError::bad_request(format_db_unsupported_object_source(profile.db_type, kind))
        })?;

        let params = if detail_sql.contains("$2") || detail_sql.contains("@P2") || detail_sql.matches('?').count() >= 2 {
            vec![
                schema.map(|s| CellValue::String(s.to_string())).unwrap_or(CellValue::Null),
                CellValue::String(name.to_string()),
            ]
        } else if detail_sql.contains('?') || detail_sql.contains("$1") {
            vec![CellValue::String(name.to_string())]
        } else {
            vec![]
        };

        let pooled = self.pools.borrow(connection_id).await?;
        self.pools.ensure_current(&profile)?;
        let raw = pooled
            .session()
            .execute_query(detail_sql, &params, 5000, 30, CancellationToken::new())
            .await?;

        let source = raw
            .rows
            .iter()
            .filter_map(|r| r.first().filter(|v| !v.is_null()).map(|v| v.as_display_string()))
            .collect::<Vec<_>>()
            .join("\n");

        let mut target_table = if kind == SchemaObjectKind::Trigger {
            raw.rows
                .first()
                .and_then(|r| r.get(1))
                .filter(|v| !v.is_null())
                .map(|v| v.as_display_string().trim().to_string())
                .filter(|s| !s.is_empty())
        } else {
            None
        };
        if kind == SchemaObjectKind::Trigger
            && target_table.is_none()
            && let Ok(list) = self
                .list(connection_id, SchemaObjectKind::Trigger, schema, Some(name), None)
                .await
        {
            target_table = list
                .into_iter()
                .find(|item| item.name.eq_ignore_ascii_case(name))
                .and_then(|item| item.subtype);
        }

        let mut compilation_errors = Vec::new();
        if let Some(err_sql) = dialect.compilation_errors_sql() {
            let err_params = [
                schema.map(|s| CellValue::String(s.to_string())).unwrap_or(CellValue::Null),
                CellValue::String(name.to_string()),
                CellValue::String(oracle_object_type_name(kind).to_string()),
            ];
            if let Ok(eraw) = pooled
                .session()
                .execute_query(err_sql, &err_params, 200, 10, CancellationToken::new())
                .await
            {
                for r in eraw.rows {
                    if let (Some(l), Some(t)) = (r.first(), r.get(2)) {
                        compilation_errors.push(CompilationError {
                            line: l.as_display_string().parse().unwrap_or(0),
                            position: r
                                .get(1)
                                .and_then(|v| v.as_display_string().parse().ok())
                                .unwrap_or(0),
                            text: t.as_display_string(),
                        });
                    }
                }
            }
        }

        let mut dependencies = Vec::new();
        if let Some(dep_sql) = dialect.schema_objects().dependencies_sql(kind) {
            let dep_params = if dep_sql.contains("$2")
                || dep_sql.contains("@P2")
                || dep_sql.matches('?').count() >= 2
            {
                vec![
                    schema
                        .map(|s| CellValue::String(s.to_string()))
                        .unwrap_or(CellValue::Null),
                    CellValue::String(name.to_string()),
                ]
            } else if dep_sql.contains('?') || dep_sql.contains("$1") || dep_sql.contains("@P1") {
                vec![CellValue::String(name.to_string())]
            } else {
                vec![]
            };
            if let Ok(draw) = pooled
                .session()
                .execute_query(dep_sql, &dep_params, 500, 10, CancellationToken::new())
                .await
            {
                for row in draw.rows {
                    let parts: Vec<String> = row
                        .iter()
                        .filter(|v| !v.is_null())
                        .map(|v| v.as_display_string())
                        .filter(|s| !s.trim().is_empty())
                        .collect();
                    if !parts.is_empty() {
                        dependencies.push(parts.join("."));
                    }
                }
            }
        }

        let parameters = if matches!(kind, SchemaObjectKind::Procedure | SchemaObjectKind::Function) {
            introspect_routine_params_on_session(
                pooled.session(),
                dialect.as_ref(),
                kind,
                schema,
                name,
            )
            .await
            .unwrap_or_default()
        } else {
            Vec::new()
        };

        let operations = dialect
            .capabilities()
            .schema_objects
            .into_iter()
            .find(|cap| cap.kind == kind)
            .map(|cap| cap.operations)
            .unwrap_or_default();

        Ok(SchemaObjectDetail {
            kind,
            schema_name: schema.map(Into::into),
            name: name.to_string(),
            source,
            compilation_errors,
            dependencies,
            parameters,
            operations,
            target_table,
        })
    }

    pub fn template(
        &self,
        connection_id: i64,
        kind: SchemaObjectKind,
        schema: Option<&str>,
        name: &str,
    ) -> ZqlResult<String> {
        let profile = self.store.get_connection(connection_id)?;
        let dialect = self.dialects.dialect_for(profile.db_type, &profile.jdbc_url);
        dialect
            .schema_objects()
            .template_ddl(kind, schema, name)
            .ok_or_else(|| {
                ZqlError::bad_request(format_db_unsupported_create_object(profile.db_type, kind))
            })
    }

    pub fn preview_lifecycle(
        &self,
        connection_id: i64,
        req: &SchemaObjectLifecycleRequest,
    ) -> ZqlResult<SchemaObjectLifecycleResponse> {
        self.preview_lifecycle_for_table(connection_id, req, None)
    }

    /// Preview lifecycle DDL with an explicit optional `target_table` (required for PostgreSQL / SQL Server
    /// trigger DROP / ENABLE / DISABLE when `req.name` does not encode `table.trigger`).
    pub fn preview_lifecycle_for_table(
        &self,
        connection_id: i64,
        req: &SchemaObjectLifecycleRequest,
        target_table: Option<&str>,
    ) -> ZqlResult<SchemaObjectLifecycleResponse> {
        let profile = self.store.get_connection(connection_id)?;
        let dialect = self.dialects.dialect_for(profile.db_type, &profile.jdbc_url);
        let objs = dialect.schema_objects();

        let sql = match req.operation {
            SchemaObjectOperation::Create | SchemaObjectOperation::Replace => {
                let ddl = req
                    .ddl
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| ZqlError::bad_request(OpsMsg::ObjectDdlEmpty.text()))?;
                objs.create_or_replace_sql(req.kind, ddl)
            }
            SchemaObjectOperation::Drop => objs
                .drop_sql_for_table(req.kind, req.schema_name.as_deref(), &req.name, target_table)
                .ok_or_else(|| {
                    if req.kind == SchemaObjectKind::Trigger {
                        ZqlError::bad_request(OpsMsg::DropTriggerRequiresTable.text())
                    } else {
                        ZqlError::bad_request(OpsMsg::DropObjectKindUnsupported.text())
                    }
                })?,
            SchemaObjectOperation::Refresh => objs
                .refresh_sql(req.schema_name.as_deref(), &req.name)
                .ok_or_else(|| {
                    ZqlError::bad_request(OpsMsg::RefreshMaterializedViewUnsupported.text())
                })?,
            SchemaObjectOperation::Enable => objs
                .toggle_trigger_sql_for_table(
                    req.schema_name.as_deref(),
                    &req.name,
                    target_table,
                    true,
                )
                .ok_or_else(|| ZqlError::bad_request(OpsMsg::EnableTriggerUnsupported.text()))?,
            SchemaObjectOperation::Disable => objs
                .toggle_trigger_sql_for_table(
                    req.schema_name.as_deref(),
                    &req.name,
                    target_table,
                    false,
                )
                .ok_or_else(|| ZqlError::bad_request(OpsMsg::DisableTriggerUnsupported.text()))?,
            _ => {
                return Err(ZqlError::bad_request(
                    OpsMsg::ObjectLifecycleOpUnsupported.text(),
                ));
            }
        };

        Ok(SchemaObjectLifecycleResponse {
            statements: vec![sql],
            executed: false,
            compilation_errors: vec![],
        })
    }

    pub async fn execute_lifecycle(
        &self,
        connection_id: i64,
        req: &SchemaObjectLifecycleRequest,
        actor: &str,
    ) -> ZqlResult<SchemaObjectLifecycleResponse> {
        self.execute_lifecycle_for_table(connection_id, req, None, actor)
            .await
    }

    /// Execute lifecycle DDL with an optional `target_table` (automatically resolving trigger's
    /// owning table from `list().subtype` when omitted for PostgreSQL / SQL Server triggers) and
    /// activating `req.schema_name` on the session before execution.
    pub async fn execute_lifecycle_for_table(
        &self,
        connection_id: i64,
        req: &SchemaObjectLifecycleRequest,
        target_table: Option<&str>,
        actor: &str,
    ) -> ZqlResult<SchemaObjectLifecycleResponse> {
        let profile = self.store.get_connection(connection_id)?;
        ExecutionGuard::check_execution(
            &profile,
            StatementKind::Ddl,
            req.production_confirmation.as_deref(),
            &[],
            true,
        )?;

        let mut resolved_table: Option<String> = target_table
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);

        let preview = match self.preview_lifecycle_for_table(
            connection_id,
            req,
            resolved_table.as_deref(),
        ) {
            Ok(p) => p,
            Err(first_err)
                if resolved_table.is_none()
                    && req.kind == SchemaObjectKind::Trigger
                    && matches!(
                        req.operation,
                        SchemaObjectOperation::Drop
                            | SchemaObjectOperation::Enable
                            | SchemaObjectOperation::Disable
                    )
                    && !req.name.contains('.') =>
            {
                if let Ok(triggers) = self
                    .list(
                        connection_id,
                        SchemaObjectKind::Trigger,
                        req.schema_name.as_deref(),
                        Some(&req.name),
                        None,
                    )
                    .await
                {
                    resolved_table = triggers
                        .into_iter()
                        .find(|t| t.name.eq_ignore_ascii_case(&req.name))
                        .and_then(|t| t.subtype);
                }
                if resolved_table.is_some() {
                    self.preview_lifecycle_for_table(
                        connection_id,
                        req,
                        resolved_table.as_deref(),
                    )?
                } else {
                    return Err(first_err);
                }
            }
            Err(err) => return Err(err),
        };

        let mut pooled = self.pools.borrow(connection_id).await?;
        self.pools.ensure_current(&profile)?;
        let orig_ns = pooled.select_namespace(req.schema_name.as_deref().map(str::trim)).await?;
        let exec_res: ZqlResult<()> = async {
            for stmt in &preview.statements {
                pooled
                    .session()
                    .execute_update(stmt, &[], 60, CancellationToken::new())
                    .await?;
            }
            Ok(())
        }
        .await;
        pooled.restore_namespace(orig_ns.as_deref()).await;
        exec_res?;

        self.metadata.invalidate_connection(connection_id).await;

        let compilation_errors = if matches!(
            req.operation,
            SchemaObjectOperation::Create | SchemaObjectOperation::Replace
        ) {
            self.detail(connection_id, req.kind, req.schema_name.as_deref(), &req.name)
                .await
                .map(|d| d.compilation_errors)
                .unwrap_or_default()
        } else {
            vec![]
        };

        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "SQL_EXECUTE".into(),
            connection_id: Some(connection_id),
            target: Some(format!("connection:{connection_id} {:?}:{}", req.kind, req.name)),
            detail: Some(format!("{:?}", req.operation)),
            ..Default::default()
        });

        Ok(SchemaObjectLifecycleResponse {
            statements: preview.statements,
            executed: true,
            compilation_errors,
        })
    }
}

pub(crate) async fn introspect_routine_params_on_session(
    session: &Arc<dyn crate::drivers::DbSession>,
    dialect: &dyn zql_dialects::DatabaseDialect,
    kind: SchemaObjectKind,
    schema: Option<&str>,
    name: &str,
) -> ZqlResult<Vec<RoutineParameterMeta>> {
    // 1. Prefer native driver / external agent RPC (`session.inspect_routine_parameters`)
    if let Ok(Some(agent_params)) = session
        .inspect_routine_parameters(kind, schema, name, None)
        .await
        && !agent_params.is_empty()
    {
        return Ok(agent_params);
    }

    // 2. Fallback to dialect dictionary SQL (`SchemaObjectSql::routine_parameters_sql`)
    let Some(param_sql) = dialect.schema_objects().routine_parameters_sql(kind) else {
        return Ok(Vec::new());
    };
    let bind_params = if param_sql.contains("$2")
        || param_sql.contains("@P2")
        || param_sql.matches('?').count() >= 2
    {
        vec![
            schema
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| CellValue::String(s.to_string()))
                .unwrap_or(CellValue::Null),
            CellValue::String(name.to_string()),
        ]
    } else if param_sql.contains('?') || param_sql.contains("$1") || param_sql.contains("@P1") {
        vec![CellValue::String(name.to_string())]
    } else {
        vec![]
    };

    let raw = session
        .execute_query(param_sql, &bind_params, 500, 15, CancellationToken::new())
        .await?;
    Ok(parse_routine_param_rows(&raw.rows))
}

pub(crate) fn parse_routine_param_rows(rows: &[Vec<CellValue>]) -> Vec<RoutineParameterMeta> {
    rows.iter()
        .enumerate()
        .map(|(idx, row)| {
            let name = row
                .first()
                .filter(|v| !v.is_null())
                .map(|v| v.as_display_string().trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("arg_{}", idx + 1));
            let mode_raw = row
                .get(1)
                .filter(|v| !v.is_null())
                .map(|v| v.as_display_string())
                .unwrap_or_else(|| "IN".into());
            let mode = match mode_raw.trim().to_ascii_uppercase().as_str() {
                "IN" => RoutineParameterMode::In,
                "OUT" | "RESULT" => RoutineParameterMode::Out,
                "INOUT" | "IN/OUT" | "IN_OUT" => RoutineParameterMode::InOut,
                "RETURN" | "RETURN_VALUE" => RoutineParameterMode::Return,
                _ => RoutineParameterMode::In,
            };
            let data_type = row
                .get(2)
                .filter(|v| !v.is_null())
                .map(|v| v.as_display_string().trim().to_string())
                .unwrap_or_default();
            let nullable = match row.get(3) {
                Some(CellValue::Bool(b)) => *b,
                Some(CellValue::Int(n)) => *n != 0,
                Some(CellValue::String(s)) => !matches!(
                    s.trim().to_ascii_uppercase().as_str(),
                    "0" | "NO" | "FALSE" | "N"
                ),
                _ => true,
            };
            let default_value = row
                .get(4)
                .filter(|v| !v.is_null())
                .map(|v| v.as_display_string())
                .filter(|s| !s.is_empty());
            let ordinal_position = match row.get(5) {
                Some(CellValue::Int(n)) if *n >= 0 => *n as usize,
                Some(CellValue::String(s)) => s.trim().parse::<usize>().unwrap_or(idx + 1),
                _ => idx + 1,
            };
            let specific_name = row
                .get(6)
                .filter(|v| !v.is_null())
                .map(|v| v.as_display_string())
                .filter(|s| !s.is_empty());
            RoutineParameterMeta {
                name,
                mode,
                data_type,
                nullable,
                default_value,
                ordinal_position,
                specific_name,
                remarks: None,
            }
        })
        .collect()
}

/// Format `SchemaObjectKind` for Oracle `ALL_ERRORS.TYPE` (`MATERIALIZED VIEW` includes a space).
pub fn oracle_object_type_name(kind: SchemaObjectKind) -> &'static str {
    match kind {
        SchemaObjectKind::View => "VIEW",
        SchemaObjectKind::MaterializedView => "MATERIALIZED VIEW",
        SchemaObjectKind::Sequence => "SEQUENCE",
        SchemaObjectKind::Trigger => "TRIGGER",
        SchemaObjectKind::Procedure => "PROCEDURE",
        SchemaObjectKind::Function => "FUNCTION",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zql_core::{ConnectionRequest, DbType, DriverMode, Environment};
    use zql_store::Store;

    #[test]
    fn oracle_materialized_view_type_has_space() {
        assert_eq!(
            oracle_object_type_name(SchemaObjectKind::MaterializedView),
            "MATERIALIZED VIEW"
        );
        assert_eq!(oracle_object_type_name(SchemaObjectKind::Procedure), "PROCEDURE");
    }

    #[test]
    fn pg_and_mssql_trigger_lifecycle_uses_real_target_table_never_hardcoded() {
        let store = Arc::new(Store::open_in_memory("schema-obj-test-key").unwrap());
        let dialects = Arc::new(DialectRegistry::new());
        let pools = Arc::new(PoolRegistry::new(store.clone()));
        let metadata = Arc::new(MetadataCacheService::new(
            store.clone(),
            pools.clone(),
            dialects.clone(),
        ));
        let svc = SchemaObjectService::new(store.clone(), pools, dialects, metadata);

        let pg_conn = store
            .create_connection(&ConnectionRequest {
                name: "pg-trig".into(),
                db_type: DbType::PostgreSql,
                jdbc_url: "jdbc:postgresql://localhost:5432/demo".into(),
                username: "postgres".into(),
                password: None,
                environment: Environment::Dev,
                readonly: false,
                driver_mode: DriverMode::Auto,
                group_name: None,
                tags: None,
                default_schema: None,
                init_sql: None,
                description: None,
                ssh: None,
            })
            .unwrap();

        let drop_req = SchemaObjectLifecycleRequest {
            kind: SchemaObjectKind::Trigger,
            operation: SchemaObjectOperation::Drop,
            schema_name: Some("public".into()),
            name: "trg_audit".into(),
            ddl: None,
            production_confirmation: None,
        };
        // Without target_table or table.trigger, PG rejects rather than emitting hardcoded target_table
        assert!(svc.preview_lifecycle(pg_conn.id, &drop_req).is_err());

        let drop_preview = svc
            .preview_lifecycle_for_table(pg_conn.id, &drop_req, Some("orders"))
            .unwrap();
        assert_eq!(
            drop_preview.statements,
            vec!["DROP TRIGGER IF EXISTS \"trg_audit\" ON \"public\".\"orders\""]
        );

        let disable_req = SchemaObjectLifecycleRequest {
            kind: SchemaObjectKind::Trigger,
            operation: SchemaObjectOperation::Disable,
            schema_name: Some("public".into()),
            name: "trg_audit".into(),
            ddl: None,
            production_confirmation: None,
        };
        let disable_preview = svc
            .preview_lifecycle_for_table(pg_conn.id, &disable_req, Some("orders"))
            .unwrap();
        assert_eq!(
            disable_preview.statements,
            vec!["ALTER TABLE \"public\".\"orders\" DISABLE TRIGGER \"trg_audit\""]
        );

        let mssql_conn = store
            .create_connection(&ConnectionRequest {
                name: "ms-trig".into(),
                db_type: DbType::SqlServer,
                jdbc_url: "jdbc:sqlserver://localhost:1433;databaseName=demo".into(),
                username: "sa".into(),
                password: None,
                environment: Environment::Dev,
                readonly: false,
                driver_mode: DriverMode::Auto,
                group_name: None,
                tags: None,
                default_schema: None,
                init_sql: None,
                description: None,
                ssh: None,
            })
            .unwrap();

        let ms_enable = SchemaObjectLifecycleRequest {
            kind: SchemaObjectKind::Trigger,
            operation: SchemaObjectOperation::Enable,
            schema_name: Some("dbo".into()),
            name: "trg_orders".into(),
            ddl: None,
            production_confirmation: None,
        };
        let ms_preview = svc
            .preview_lifecycle_for_table(mssql_conn.id, &ms_enable, Some("orders"))
            .unwrap();
        assert_eq!(
            ms_preview.statements,
            vec!["ENABLE TRIGGER [dbo].[trg_orders] ON [dbo].[orders]"]
        );
    }
}
