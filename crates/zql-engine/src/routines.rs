use crate::drivers::{
    AgentRoutineInvokeParams, AgentRoutineParam, uses_postgres_wire_protocol,
};
use crate::metadata::MetadataCacheService;
use crate::pool::PoolRegistry;
use crate::schema_objects::introspect_routine_params_on_session;
use crate::sql::SqlExecutionRegistry;
use zql_core::{
    CellValue, DbType, ExecutionGuard, ExtraResultSet, RoutineParameterMeta, RoutineParameterMode,
    SchemaObjectKind, SqlResult, StatementKind, ZqlResult,
};
use zql_dialects::DialectRegistry;
use zql_store::{NewAuditEvent, Store};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Instant;
use uuid::Uuid;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "UPPERCASE")]
pub enum RoutineParamMode {
    In,
    Out,
    InOut,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct RoutineParamInput {
    pub name: String,
    pub mode: RoutineParamMode,
    pub value: CellValue,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct RoutineInvokeRequest {
    pub connection_id: i64,
    pub kind: SchemaObjectKind, // Procedure | Function
    pub schema_name: Option<String>,
    pub name: String,
    #[serde(default)]
    pub params: Vec<RoutineParamInput>,
    pub execution_id: Option<String>,
    pub timeout_secs: Option<u64>,
    pub production_confirmation: Option<String>,
    pub actor: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct RoutineInvokeResponse {
    pub elapsed_ms: u64,
    pub return_value: Option<CellValue>,
    pub out_params: Vec<(String, CellValue)>,
    pub result_sets: Vec<SqlResult>,
    pub output_lines: Vec<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

pub struct RoutineInvocationService {
    store: Arc<Store>,
    pools: Arc<PoolRegistry>,
    dialects: Arc<DialectRegistry>,
    executions: Arc<SqlExecutionRegistry>,
    metadata: Option<Arc<MetadataCacheService>>,
}

impl RoutineInvocationService {
    pub fn new(
        store: Arc<Store>,
        pools: Arc<PoolRegistry>,
        dialects: Arc<DialectRegistry>,
        executions: Arc<SqlExecutionRegistry>,
    ) -> Self {
        Self {
            store,
            pools,
            dialects,
            executions,
            metadata: None,
        }
    }

    pub fn with_metadata(mut self, metadata: Arc<MetadataCacheService>) -> Self {
        self.metadata = Some(metadata);
        self
    }

    /// Invoke a stored procedure or function with bound parameters, cancellation, warnings/`DBMS_OUTPUT`,
    /// multi-result sets, `sql_history` recording, metadata invalidation, and audit.
    pub async fn invoke(&self, req: &RoutineInvokeRequest) -> ZqlResult<RoutineInvokeResponse> {
        let profile = self.store.get_connection(req.connection_id)?;
        ExecutionGuard::check_execution(
            &profile,
            StatementKind::Unknown,
            req.production_confirmation.as_deref(),
            &[],
            true,
        )?;
        let dialect = self.dialects.dialect_for(profile.db_type, &profile.jdbc_url);
        let qualified = dialect.qualified_name(req.schema_name.as_deref(), &req.name);
        let numbered = uses_postgres_wire_protocol(profile.db_type, &profile.jdbc_url);
        let is_mysql_family = profile.db_type.is_mysql_compatible();
        let actor = req.actor.as_deref().unwrap_or("desktop");
        let history_sql = format!(
            "{} {}({})",
            match req.kind {
                SchemaObjectKind::Function => "SELECT",
                _ if profile.db_type == DbType::SqlServer => "EXEC",
                _ => "CALL",
            },
            qualified,
            req.params
                .iter()
                .map(|p| format!("{:?}:{}", p.mode, p.name))
                .collect::<Vec<_>>()
                .join(", ")
        );

        let exec_id = req
            .execution_id
            .clone()
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let lease = self.executions.acquire(&exec_id)?;
        let cancel = lease.token.clone();
        let timeout = req.timeout_secs.unwrap_or(60);
        let started = Instant::now();

        let mut pooled = self.pools.borrow(profile.id).await?;
        let orig_ns = pooled.session().current_namespace().await.ok().flatten();
        if let Some(ns) = req.schema_name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let _ = pooled.session().activate_namespace(ns).await;
        }
        // Clear any stale session warnings/notices before executing this routine
        pooled.session().clear_session_warnings().await;

        // Best-effort parameter metadata introspection to enrich Agent RPC / SQL Server DECLARE types
        let param_metas = introspect_routine_params_on_session(
            pooled.session(),
            dialect.as_ref(),
            req.kind,
            req.schema_name.as_deref(),
            &req.name,
        )
        .await
        .unwrap_or_default();

        // Path 1: Out-of-process Agent RPC (`session.invoke_routine`) — full Oracle / OB-Oracle / DM
        // support for IN/OUT/INOUT/RETURN, SYS_REFCURSOR, multi-result sets, DBMS_OUTPUT & SQLWarning.
        let agent_params = build_agent_routine_params(req, &param_metas);
        let agent_req = AgentRoutineInvokeParams {
            kind: req.kind,
            schema_name: req.schema_name.clone(),
            name: req.name.clone(),
            params: agent_params,
            max_rows: 5000,
            timeout_secs: timeout,
        };
        let agent_attempt = pooled
            .session()
            .invoke_routine(&agent_req, cancel.clone())
            .await;

        match agent_attempt {
            Ok(Some(agent_res)) => {
                if let Some(ns) = orig_ns.as_deref() {
                    let _ = pooled.session().activate_namespace(ns).await;
                }
                drop(lease);
                let elapsed_ms = started.elapsed().as_millis() as u64;
                let mut output_lines = agent_res.output_lines;
                for w in &agent_res.warnings {
                    if !w.trim().is_empty() && !output_lines.contains(w) {
                        output_lines.push(w.clone());
                    }
                }
                let result_sets: Vec<SqlResult> = agent_res
                    .result_sets
                    .into_iter()
                    .filter(|rs| !rs.columns.is_empty() || !rs.rows.is_empty())
                    .map(|rs| extra_rs_to_sql_result(rs, elapsed_ms, &agent_res.warnings))
                    .collect();

                self.record_success(
                    profile.id,
                    req.kind,
                    &req.name,
                    &history_sql,
                    elapsed_ms,
                    actor,
                )
                .await;

                return Ok(RoutineInvokeResponse {
                    elapsed_ms,
                    return_value: agent_res.return_value,
                    out_params: agent_res.out_params,
                    result_sets,
                    output_lines,
                    warnings: agent_res.warnings,
                });
            }
            Err(err) => {
                if matches!(
                    err.code,
                    zql_core::ErrorCode::SqlCancelled | zql_core::ErrorCode::SqlTimeout
                ) {
                    pooled.mark_broken();
                } else if let Some(ns) = orig_ns.as_deref() {
                    let _ = pooled.session().activate_namespace(ns).await;
                }
                drop(lease);
                let elapsed_ms = started.elapsed().as_millis() as u64;
                self.record_failure(
                    profile.id,
                    req.kind,
                    &req.name,
                    &history_sql,
                    elapsed_ms,
                    &err.message,
                    actor,
                );
                return Err(err);
            }
            Ok(None) => {
                // Native in-process driver path below
            }
        }

        // Path 2: Native in-process drivers (SQL Server, MySQL/MariaDB/OB-MySQL, PostgreSQL/H2-PG, etc.)
        let mut bind_vals = Vec::new();
        let mut mysql_out_vars: Vec<(String, String, Option<CellValue>)> = Vec::new();
        let mut mssql_out_names: Vec<String> = Vec::new();
        let mut declared_out_names: Vec<String> = Vec::new();

        let call_sql = if profile.db_type == DbType::SqlServer
            && req.kind != SchemaObjectKind::Function
            && req
                .params
                .iter()
                .any(|p| matches!(p.mode, RoutineParamMode::Out | RoutineParamMode::InOut))
        {
            let (batch_sql, batch_binds, out_names) =
                build_mssql_proc_output_batch(&qualified, &req.params, &param_metas);
            bind_vals = batch_binds;
            mssql_out_names = out_names;
            batch_sql
        } else {
            let mut placeholders = Vec::new();
            for (idx, p) in req.params.iter().enumerate() {
                match p.mode {
                    RoutineParamMode::In => {
                        bind_vals.push(p.value.clone());
                        placeholders.push(if numbered {
                            format!("${}", bind_vals.len())
                        } else {
                            "?".into()
                        });
                    }
                    RoutineParamMode::InOut => {
                        declared_out_names.push(p.name.clone());
                        if is_mysql_family && req.kind != SchemaObjectKind::Function {
                            let var = format!("@_zql_out_{idx}");
                            placeholders.push(var.clone());
                            mysql_out_vars.push((p.name.clone(), var, Some(p.value.clone())));
                        } else {
                            bind_vals.push(p.value.clone());
                            placeholders.push(if numbered {
                                format!("${}", bind_vals.len())
                            } else {
                                "?".into()
                            });
                        }
                    }
                    RoutineParamMode::Out => {
                        declared_out_names.push(p.name.clone());
                        if is_mysql_family && req.kind != SchemaObjectKind::Function {
                            let var = format!("@_zql_out_{idx}");
                            placeholders.push(var.clone());
                            mysql_out_vars.push((p.name.clone(), var, None));
                        } else if numbered {
                            // PostgreSQL / H2-PG CALL accepts NULL placeholder for OUT parameters
                            placeholders.push("NULL".into());
                        } else {
                            bind_vals.push(CellValue::Null);
                            placeholders.push("?".into());
                        }
                    }
                }
            }
            let args_sql = placeholders.join(", ");
            match req.kind {
                SchemaObjectKind::Function => {
                    if profile.db_type.is_oracle_family() {
                        format!("SELECT {qualified}({args_sql}) AS return_value FROM DUAL")
                    } else {
                        format!("SELECT {qualified}({args_sql}) AS return_value")
                    }
                }
                _ => match profile.db_type {
                    DbType::SqlServer => {
                        if args_sql.is_empty() {
                            format!("EXEC {qualified}")
                        } else {
                            format!("EXEC {qualified} {args_sql}")
                        }
                    }
                    _ => format!("CALL {qualified}({args_sql})"),
                },
            }
        };

        // Initialize MySQL/MariaDB session user variables for OUT/INOUT parameters
        for (_, var, init_val) in &mysql_out_vars {
            let (set_sql, set_binds) = match init_val {
                Some(v) => (format!("SET {var} = ?"), vec![v.clone()]),
                None => (format!("SET {var} = NULL"), vec![]),
            };
            if let Err(err) = pooled
                .session()
                .execute_update(&set_sql, &set_binds, 10, cancel.clone())
                .await
            {
                if let Some(ns) = orig_ns.as_deref() {
                    let _ = pooled.session().activate_namespace(ns).await;
                }
                drop(lease);
                let elapsed_ms = started.elapsed().as_millis() as u64;
                self.record_failure(
                    profile.id,
                    req.kind,
                    &req.name,
                    &history_sql,
                    elapsed_ms,
                    &err.message,
                    actor,
                );
                return Err(err);
            }
        }
        // Clear any warnings produced by SET before invoking the routine itself
        if !mysql_out_vars.is_empty() {
            pooled.session().clear_session_warnings().await;
        }

        let res = pooled
            .session()
            .execute_multi_query(&call_sql, &bind_vals, 5000, timeout, cancel.clone())
            .await;

        let is_session_desynced = matches!(
            &res,
            Err(e) if matches!(e.code, zql_core::ErrorCode::SqlCancelled | zql_core::ErrorCode::SqlTimeout)
        );
        if is_session_desynced {
            pooled.mark_broken();
        }
        drop(lease);

        let elapsed_ms = started.elapsed().as_millis() as u64;

        match res {
            Ok(mut raw) => {
                // Collect warnings & notices (PostgreSQL RAISE NOTICE / MySQL SHOW WARNINGS)
                let mut warnings = std::mem::take(&mut raw.warnings);
                for w in pooled.session().drain_session_warnings().await {
                    if !w.trim().is_empty() && !warnings.contains(&w) {
                        warnings.push(w);
                    }
                }
                let output_lines = warnings.clone();

                // Assemble all returned result sets in order
                let mut all_sets: Vec<ExtraResultSet> = Vec::new();
                if !raw.columns.is_empty() || !raw.rows.is_empty() {
                    all_sets.push(ExtraResultSet {
                        name: None,
                        columns: raw.columns,
                        rows: raw.rows,
                        affected_rows: raw.affected_rows,
                        has_more: raw.has_more,
                    });
                }
                all_sets.extend(raw.extra_result_sets);

                // Populate OUT / INOUT parameters
                let mut out_params: Vec<(String, CellValue)> = Vec::new();
                if !mssql_out_names.is_empty() {
                    // Pop the trailing `SELECT @_zql_out_0, ...` result set synthesized by build_mssql_proc_output_batch
                    if let Some(out_rs) = all_sets.pop()
                        && let Some(first_row) = out_rs.rows.first()
                    {
                        for (name, val) in mssql_out_names.iter().zip(first_row.iter()) {
                            out_params.push((name.clone(), val.clone()));
                        }
                    }
                } else if !mysql_out_vars.is_empty() {
                    let select_exprs: Vec<String> = mysql_out_vars
                        .iter()
                        .map(|(_, var, _)| var.clone())
                        .collect();
                    let fetch_out_sql = format!("SELECT {}", select_exprs.join(", "));
                    if let Ok(out_raw) = pooled
                        .session()
                        .execute_query(
                            &fetch_out_sql,
                            &[],
                            1,
                            10,
                            tokio_util::sync::CancellationToken::new(),
                        )
                        .await
                        && let Some(first_row) = out_raw.rows.first()
                    {
                        for ((name, _, _), val) in mysql_out_vars.iter().zip(first_row.iter()) {
                            out_params.push((name.clone(), val.clone()));
                        }
                    }
                } else if !declared_out_names.is_empty()
                    && req.kind != SchemaObjectKind::Function
                    && let Some(first_rs) = all_sets.first()
                    && let Some(first_row) = first_rs.rows.first()
                {
                    for (idx, param_name) in declared_out_names.iter().enumerate() {
                        let matched = first_rs
                            .columns
                            .iter()
                            .position(|c| c.label.eq_ignore_ascii_case(param_name))
                            .or(if idx < first_row.len() {
                                Some(idx)
                            } else {
                                None
                            });
                        if let Some(col_idx) = matched
                            && let Some(val) = first_row.get(col_idx)
                        {
                            out_params.push((param_name.clone(), val.clone()));
                        }
                    }
                }

                if !pooled.is_broken()
                    && let Some(ns) = orig_ns.as_deref()
                {
                    let _ = pooled.session().activate_namespace(ns).await;
                }

                let return_value = if req.kind == SchemaObjectKind::Function {
                    all_sets
                        .first()
                        .and_then(|rs| rs.rows.first())
                        .and_then(|r| r.first())
                        .cloned()
                } else {
                    None
                };

                let result_sets: Vec<SqlResult> = all_sets
                    .into_iter()
                    .filter(|rs| !rs.columns.is_empty())
                    .map(|rs| extra_rs_to_sql_result(rs, elapsed_ms, &warnings))
                    .collect();

                self.record_success(
                    profile.id,
                    req.kind,
                    &req.name,
                    &history_sql,
                    elapsed_ms,
                    actor,
                )
                .await;

                Ok(RoutineInvokeResponse {
                    elapsed_ms,
                    return_value,
                    out_params,
                    result_sets,
                    output_lines,
                    warnings,
                })
            }
            Err(err) => {
                if !pooled.is_broken()
                    && let Some(ns) = orig_ns.as_deref()
                {
                    let _ = pooled.session().activate_namespace(ns).await;
                }
                self.record_failure(
                    profile.id,
                    req.kind,
                    &req.name,
                    &history_sql,
                    elapsed_ms,
                    &err.message,
                    actor,
                );
                Err(err)
            }
        }
    }

    async fn record_success(
        &self,
        connection_id: i64,
        kind: SchemaObjectKind,
        name: &str,
        history_sql: &str,
        elapsed_ms: u64,
        actor: &str,
    ) {
        let _ = self.store.insert_sql_history(
            connection_id,
            history_sql,
            "RoutineCall",
            "SUCCESS",
            elapsed_ms as i64,
            None,
            actor,
        );
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "OBJECT_INVOKE".into(),
            connection_id: Some(connection_id),
            target: Some(format!("connection:{connection_id} {kind:?}:{name}")),
            detail: Some(format!("elapsedMs={elapsed_ms}")),
            ..Default::default()
        });
        if kind == SchemaObjectKind::Procedure
            && let Some(ref meta) = self.metadata
        {
            meta.invalidate_connection(connection_id).await;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn record_failure(
        &self,
        connection_id: i64,
        kind: SchemaObjectKind,
        name: &str,
        history_sql: &str,
        elapsed_ms: u64,
        error_message: &str,
        actor: &str,
    ) {
        let _ = self.store.insert_sql_history(
            connection_id,
            history_sql,
            "RoutineCall",
            "FAILED",
            elapsed_ms as i64,
            Some(error_message),
            actor,
        );
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "OBJECT_INVOKE_FAILED".into(),
            connection_id: Some(connection_id),
            target: Some(format!("connection:{connection_id} {kind:?}:{name}")),
            detail: Some(error_message.to_string()),
            ..Default::default()
        });
    }
}

fn extra_rs_to_sql_result(
    rs: ExtraResultSet,
    elapsed_ms: u64,
    warnings: &[String],
) -> SqlResult {
    let row_len = rs.rows.len();
    SqlResult {
        columns: rs.columns,
        rows: rs.rows,
        row_locators: vec![None; row_len],
        affected_rows: rs.affected_rows,
        elapsed_ms,
        has_more: rs.has_more,
        offset: 0,
        page_size: 5000,
        pageable: false,
        editable: false,
        edit_schema: None,
        edit_table: None,
        warnings: warnings.to_vec(),
        compilation_errors: vec![],
    }
}

fn build_agent_routine_params(
    req: &RoutineInvokeRequest,
    metas: &[RoutineParameterMeta],
) -> Vec<AgentRoutineParam> {
    let mut out = Vec::with_capacity(req.params.len() + 1);
    if req.kind == SchemaObjectKind::Function
        && let Some(ret_meta) = metas
            .iter()
            .find(|m| m.mode == RoutineParameterMode::Return)
    {
        out.push(AgentRoutineParam {
            name: ret_meta.name.clone(),
            mode: RoutineParameterMode::Return,
            value: CellValue::Null,
            sql_type: (!ret_meta.data_type.is_empty()).then(|| ret_meta.data_type.clone()),
            jdbc_type: None,
        });
    }
    let non_return_metas: Vec<&RoutineParameterMeta> = metas
        .iter()
        .filter(|m| m.mode != RoutineParameterMode::Return)
        .collect();
    for (idx, p) in req.params.iter().enumerate() {
        let matched_meta = non_return_metas
            .iter()
            .find(|m| m.name.eq_ignore_ascii_case(&p.name))
            .or_else(|| non_return_metas.get(idx))
            .copied();
        let mode = match p.mode {
            RoutineParamMode::In => RoutineParameterMode::In,
            RoutineParamMode::Out => RoutineParameterMode::Out,
            RoutineParamMode::InOut => RoutineParameterMode::InOut,
        };
        out.push(AgentRoutineParam {
            name: p.name.clone(),
            mode,
            value: p.value.clone(),
            sql_type: matched_meta
                .map(|m| m.data_type.clone())
                .filter(|s| !s.is_empty()),
            jdbc_type: None,
        });
    }
    out
}

fn sanitize_mssql_declare_type(raw: Option<&str>) -> String {
    let Some(t) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return "NVARCHAR(MAX)".into();
    };
    let lower = t.to_ascii_lowercase();
    match lower.as_str() {
        "varchar" | "nvarchar" | "char" | "nchar" | "varbinary" => format!("{t}(MAX)"),
        "int" | "bigint" | "smallint" | "tinyint" | "bit" | "float" | "real" | "date"
        | "datetime" | "datetime2" | "smalldatetime" | "time" | "datetimeoffset"
        | "uniqueidentifier" | "money" | "smallmoney" | "xml" | "sql_variant" => t.to_string(),
        "decimal" | "numeric" => "DECIMAL(38,10)".into(),
        _ if t
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '(' | ')' | ',' | ' ')) =>
        {
            t.to_string()
        }
        _ => "NVARCHAR(MAX)".into(),
    }
}

/// Build a T-SQL batch that declares local variables for `OUT`/`INOUT` parameters,
/// runs `EXEC <qualified> ... OUTPUT`, and selects the resulting output values as the final result set.
pub(crate) fn build_mssql_proc_output_batch(
    qualified: &str,
    params: &[RoutineParamInput],
    metas: &[RoutineParameterMeta],
) -> (String, Vec<CellValue>, Vec<String>) {
    let mut decls = Vec::new();
    let mut exec_args = Vec::new();
    let mut select_cols = Vec::new();
    let mut binds = Vec::new();
    let mut out_names = Vec::new();

    let non_return_metas: Vec<&RoutineParameterMeta> = metas
        .iter()
        .filter(|m| m.mode != RoutineParameterMode::Return)
        .collect();

    for (idx, p) in params.iter().enumerate() {
        let matched_meta = non_return_metas
            .iter()
            .find(|m| {
                let mn = m.name.trim_start_matches('@');
                let pn = p.name.trim_start_matches('@');
                mn.eq_ignore_ascii_case(pn)
            })
            .or_else(|| non_return_metas.get(idx))
            .copied();

        let param_ident = {
            let trimmed = p.name.trim();
            if trimmed.is_empty() {
                None
            } else if trimmed.starts_with('@') {
                Some(trimmed.to_string())
            } else if trimmed
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                Some(format!("@{trimmed}"))
            } else {
                None
            }
        };

        match p.mode {
            RoutineParamMode::In => {
                binds.push(p.value.clone());
                if let Some(pname) = param_ident {
                    exec_args.push(format!("{pname} = ?"));
                } else {
                    exec_args.push("?".into());
                }
            }
            RoutineParamMode::InOut => {
                let var = format!("@_zql_out_{idx}");
                let decl_ty = sanitize_mssql_declare_type(matched_meta.map(|m| m.data_type.as_str()));
                binds.push(p.value.clone());
                decls.push(format!("DECLARE {var} {decl_ty} = ?;"));
                if let Some(pname) = param_ident {
                    exec_args.push(format!("{pname} = {var} OUTPUT"));
                } else {
                    exec_args.push(format!("{var} OUTPUT"));
                }
                let alias = p.name.trim_start_matches('@').replace(']', "]]");
                select_cols.push(format!("{var} AS [{alias}]"));
                out_names.push(p.name.clone());
            }
            RoutineParamMode::Out => {
                let var = format!("@_zql_out_{idx}");
                let decl_ty = sanitize_mssql_declare_type(matched_meta.map(|m| m.data_type.as_str()));
                decls.push(format!("DECLARE {var} {decl_ty};"));
                if let Some(pname) = param_ident {
                    exec_args.push(format!("{pname} = {var} OUTPUT"));
                } else {
                    exec_args.push(format!("{var} OUTPUT"));
                }
                let alias = p.name.trim_start_matches('@').replace(']', "]]");
                select_cols.push(format!("{var} AS [{alias}]"));
                out_names.push(p.name.clone());
            }
        }
    }

    let mut script = decls.join("\n");
    if !script.is_empty() {
        script.push('\n');
    }
    if exec_args.is_empty() {
        script.push_str(&format!("EXEC {qualified};"));
    } else {
        script.push_str(&format!("EXEC {qualified} {};", exec_args.join(", ")));
    }
    if !select_cols.is_empty() {
        script.push_str(&format!("\nSELECT {};", select_cols.join(", ")));
    }
    (script, binds, out_names)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_mssql_proc_output_batch_with_declare_exec_and_select() {
        let params = vec![
            RoutineParamInput {
                name: "p_id".into(),
                mode: RoutineParamMode::In,
                value: CellValue::Int(7),
            },
            RoutineParamInput {
                name: "p_total".into(),
                mode: RoutineParamMode::InOut,
                value: CellValue::Int(10),
            },
            RoutineParamInput {
                name: "@p_msg".into(),
                mode: RoutineParamMode::Out,
                value: CellValue::Null,
            },
        ];
        let metas = vec![
            RoutineParameterMeta {
                name: "@p_id".into(),
                mode: RoutineParameterMode::In,
                data_type: "int".into(),
                nullable: false,
                default_value: None,
                ordinal_position: 1,
                specific_name: None,
                remarks: None,
            },
            RoutineParameterMeta {
                name: "@p_total".into(),
                mode: RoutineParameterMode::InOut,
                data_type: "int".into(),
                nullable: true,
                default_value: None,
                ordinal_position: 2,
                specific_name: None,
                remarks: None,
            },
            RoutineParameterMeta {
                name: "@p_msg".into(),
                mode: RoutineParameterMode::Out,
                data_type: "nvarchar".into(),
                nullable: true,
                default_value: None,
                ordinal_position: 3,
                specific_name: None,
                remarks: None,
            },
        ];
        let (sql, binds, out_names) =
            build_mssql_proc_output_batch("[dbo].[sp_calc]", &params, &metas);
        assert!(sql.contains("DECLARE @_zql_out_1 int = ?;"), "sql={sql}");
        assert!(sql.contains("DECLARE @_zql_out_2 nvarchar(MAX);"), "sql={sql}");
        assert!(
            sql.contains("EXEC [dbo].[sp_calc] @p_id = ?, @p_total = @_zql_out_1 OUTPUT, @p_msg = @_zql_out_2 OUTPUT;"),
            "sql={sql}"
        );
        assert!(
            sql.contains("SELECT @_zql_out_1 AS [p_total], @_zql_out_2 AS [p_msg];"),
            "sql={sql}"
        );
        assert_eq!(binds, vec![CellValue::Int(7), CellValue::Int(10)]);
        assert_eq!(out_names, vec!["p_total", "@p_msg"]);
    }
}
