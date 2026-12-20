use crate::drivers::uses_postgres_wire_protocol;
use crate::pool::PoolRegistry;
use crate::sql::SqlExecutionRegistry;
use zql_core::{
    CellValue, DbType, ExecutionGuard, ZqlResult, SchemaObjectKind, SqlResult, StatementKind,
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
}

pub struct RoutineInvocationService {
    store: Arc<Store>,
    pools: Arc<PoolRegistry>,
    dialects: Arc<DialectRegistry>,
    executions: Arc<SqlExecutionRegistry>,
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
        }
    }

    /// Invoke a stored procedure or function with bound parameters, cancellation, warnings/`DBMS_OUTPUT`, and audit.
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

        let mut bind_vals = Vec::new();
        let mut placeholders = Vec::new();
        let mut mysql_out_vars: Vec<(String, String, Option<CellValue>)> = Vec::new();
        let mut declared_out_names: Vec<String> = Vec::new();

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
        let call_sql = match req.kind {
            SchemaObjectKind::Function => {
                if profile.db_type.is_oracle_family() {
                    format!("SELECT {qualified}({args_sql}) AS return_value FROM DUAL")
                } else {
                    format!("SELECT {qualified}({args_sql}) AS return_value")
                }
            }
            _ => match profile.db_type {
                DbType::SqlServer => format!("EXEC {qualified} {args_sql}"),
                _ => format!("CALL {qualified}({args_sql})"),
            },
        };

        let exec_id = req
            .execution_id
            .clone()
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let lease = self.executions.acquire(&exec_id)?;
        let cancel = lease.token.clone();
        let timeout = req.timeout_secs.unwrap_or(60);
        let started = Instant::now();

        let mut pooled = self.pools.borrow(profile.id).await?;
        if let Some(enable_sql) = dialect.routine_output_enable_sql() {
            let _ = pooled
                .session()
                .execute_update(enable_sql, &[], 10, cancel.clone())
                .await;
        }

        // Initialize MySQL/MariaDB session user variables for OUT/INOUT parameters
        for (_, var, init_val) in &mysql_out_vars {
            let (set_sql, set_binds) = match init_val {
                Some(v) => (format!("SET {var} = ?"), vec![v.clone()]),
                None => (format!("SET {var} = NULL"), vec![]),
            };
            pooled
                .session()
                .execute_update(&set_sql, &set_binds, 10, cancel.clone())
                .await?;
        }

        let res = pooled
            .session()
            .execute_query(&call_sql, &bind_vals, 5000, timeout, cancel.clone())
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
        let actor = req.actor.as_deref().unwrap_or("desktop");

        match res {
            Ok(raw) => {
                let mut output_lines = raw.warnings.clone();

                // Fetch Oracle/OB-Oracle DBMS_OUTPUT buffer lines after routine execution
                if let Some(fetch_sql) = dialect.routine_output_fetch_call()
                    && let Ok(out_raw) = pooled
                        .session()
                        .execute_query(fetch_sql, &[], 1000, 10, tokio_util::sync::CancellationToken::new())
                        .await
                    {
                        for row in out_raw.rows {
                            if let Some(val) = row.first().filter(|v| !v.is_null()) {
                                let line = val.as_display_string();
                                if !line.is_empty() {
                                    output_lines.push(line);
                                }
                            }
                        }
                    }

                // Populate OUT / INOUT parameters
                let mut out_params: Vec<(String, CellValue)> = Vec::new();
                if !mysql_out_vars.is_empty() {
                    let select_exprs: Vec<String> = mysql_out_vars
                        .iter()
                        .map(|(_, var, _)| var.clone())
                        .collect();
                    let fetch_out_sql = format!("SELECT {}", select_exprs.join(", "));
                    if let Ok(out_raw) = pooled
                        .session()
                        .execute_query(&fetch_out_sql, &[], 1, 10, tokio_util::sync::CancellationToken::new())
                        .await
                        && let Some(first_row) = out_raw.rows.first() {
                            for ((name, _, _), val) in mysql_out_vars.iter().zip(first_row.iter()) {
                                out_params.push((name.clone(), val.clone()));
                            }
                        }
                } else if !declared_out_names.is_empty() && req.kind != SchemaObjectKind::Function
                    && let Some(first_row) = raw.rows.first() {
                        for (idx, param_name) in declared_out_names.iter().enumerate() {
                            let matched = raw
                                .columns
                                .iter()
                                .position(|c| c.label.eq_ignore_ascii_case(param_name))
                                .or(if idx < first_row.len() { Some(idx) } else { None });
                            if let Some(col_idx) = matched
                                && let Some(val) = first_row.get(col_idx) {
                                    out_params.push((param_name.clone(), val.clone()));
                                }
                        }
                    }

                let _ = self.store.append_audit_log(&NewAuditEvent {
                    actor: actor.into(),
                    action: "OBJECT_INVOKE".into(),
                    connection_id: Some(profile.id),
                    target: Some(format!("connection:{} {:?}:{}", profile.id, req.kind, req.name)),
                    detail: Some(format!("elapsedMs={elapsed_ms}")),
                    ..Default::default()
                });
                let return_value = if req.kind == SchemaObjectKind::Function {
                    raw.rows.first().and_then(|r| r.first()).cloned()
                } else {
                    None
                };
                let row_len = raw.rows.len();
                let result_sets = if raw.columns.is_empty() {
                    vec![]
                } else {
                    vec![SqlResult {
                        columns: raw.columns,
                        rows: raw.rows,
                        row_locators: vec![None; row_len],
                        affected_rows: raw.affected_rows,
                        elapsed_ms,
                        has_more: raw.has_more,
                        offset: 0,
                        page_size: 5000,
                        pageable: false,
                        editable: false,
                        edit_schema: None,
                        edit_table: None,
                        warnings: raw.warnings,
                        compilation_errors: vec![],
                    }]
                };
                Ok(RoutineInvokeResponse {
                    elapsed_ms,
                    return_value,
                    out_params,
                    result_sets,
                    output_lines,
                })
            }
            Err(err) => {
                let _ = self.store.append_audit_log(&NewAuditEvent {
                    actor: actor.into(),
                    action: "OBJECT_INVOKE_FAILED".into(),
                    connection_id: Some(profile.id),
                    target: Some(format!("connection:{} {:?}:{}", profile.id, req.kind, req.name)),
                    detail: Some(err.message.clone()),
                    ..Default::default()
                });
                Err(err)
            }
        }
    }
}
