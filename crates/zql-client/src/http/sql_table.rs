//! `HttpWorkbenchClient` implementations of [`SqlApi`] and [`TableDataApi`].

use super::HttpWorkbenchClient;
use super::transport::{
    HttpMethod, HttpRequestSpec, finalize_export_response, percent_encode, resolve_file_source,
};
use crate::{
    ClientFuture, ConnectionsApi, ExportOutcome, ExportTarget, FileSource, ImportUploadKind,
    ScriptSubmitRequest, SqlApi, TableDataApi, box_client_future,
};
use base64::Engine as _;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use zql_core::{
    CellValue, CommandWindowRequest, CommandWindowView, DataChangeBatch, DataCommitResponse,
    DataPreviewResponse, DbType, ExplainInsight, ExplainResponse, FailedSqlStat, HistoryGroup,
    HistorySummary, ImportConflictMode, ImportFormat, ImportRequest, ImportResult, MultiSqlResult,
    QueryExportRequest, ScriptEofAction, ScriptTransactionMode, SqlCommandJobRecord,
    SqlCommandLogRecord, SqlExecuteRequest, SqlFileExecutionRecord, SqlFormatOptions,
    SqlHistoryQuery, SqlHistoryRecord, SqlHistoryStats, SqlPageRequest, SqlResult,
    SqlScriptRequest, SqlScriptResponse, SqlSnippetRecord, SqlSnippetRequest, SqlStatementResult,
    SqlTransactionInfo, SqlTransactionScriptResponse, TableDataRequest, TableExportRequest,
    TableImportPreview, TablePage, ZqlResult,
};

// ── Shared Wire Decoders ─────────────────────────────────────────────────────

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FormatSqlWire {
    sql: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OkWire {
    ok: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExplainWire {
    #[serde(flatten)]
    result: SqlResult,
    #[serde(default)]
    insights: Vec<ExplainInsight>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StatementResultWire {
    index: usize,
    sql: String,
    start_line: usize,
    end_line: usize,
    status: String,
    #[serde(default)]
    result: Option<SqlResult>,
    #[serde(default, alias = "errorMessage")]
    error: Option<String>,
}

impl From<StatementResultWire> for SqlStatementResult {
    fn from(w: StatementResultWire) -> Self {
        let result = w.result.and_then(|r| {
            let empty_failure = w.error.is_some()
                && r.columns.is_empty()
                && r.rows.is_empty()
                && r.affected_rows == 0;
            if empty_failure { None } else { Some(r) }
        });
        Self {
            index: w.index,
            sql: w.sql,
            start_line: w.start_line,
            end_line: w.end_line,
            status: w.status,
            result,
            error: w.error,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScriptResponseWire {
    status: String,
    elapsed_ms: u64,
    executed_count: usize,
    #[serde(default)]
    results: Vec<StatementResultWire>,
    #[serde(default)]
    metadata_changed: Option<bool>,
    #[serde(default, alias = "transactionMessage")]
    transaction_outcome: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ActiveTxWire {
    transaction: Option<SqlTransactionInfo>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TxExecuteWire {
    transaction: SqlTransactionInfo,
    status: String,
    elapsed_ms: u64,
    executed_count: usize,
    #[serde(default)]
    results: Vec<StatementResultWire>,
    #[serde(default)]
    metadata_changed: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HistoryStatsWire {
    summary: HistorySummary,
    #[serde(default)]
    slowest: Vec<SqlHistoryRecord>,
    #[serde(default)]
    failures: Vec<HistoryGroup>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct FileTransactionWire {
    mode: String,
    end_of_file_action: String,
    transaction_control_count: i64,
    opaque_count: i64,
    commit_count: i64,
    rollback_count: i64,
    last_commit_index: Option<i64>,
    outcome: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct FileExecutionWire {
    id: i64,
    connection_id: i64,
    connection_name: String,
    target_db_type: String,
    file_name: String,
    file_path: String,
    file_size: i64,
    checksum_sha256: String,
    detected_charset: String,
    statement_delimiter: Option<String>,
    transaction_mode: String,
    end_of_file_action: String,
    transaction_control_count: i64,
    opaque_count: i64,
    commit_count: i64,
    rollback_count: i64,
    last_commit_index: Option<i64>,
    transaction_outcome: Option<String>,
    transaction: Option<FileTransactionWire>,
    status: String,
    phase: Option<String>,
    processed_bytes: i64,
    statement_total: Option<i64>,
    #[serde(alias = "successCount")]
    statement_done: i64,
    failed_start_line: Option<i64>,
    failed_end_line: Option<i64>,
    #[serde(alias = "failedSqlPreview")]
    failed_sql: Option<String>,
    compilation_errors: Option<Value>,
    message: Option<String>,
    cancel_requested: bool,
    actor: String,
    owner_agent_id: Option<String>,
    started_at: Option<String>,
    finished_at: Option<String>,
    created_at: String,
}

impl From<FileExecutionWire> for SqlFileExecutionRecord {
    fn from(w: FileExecutionWire) -> Self {
        let tx = w.transaction.unwrap_or_default();
        let transaction_mode = if !tx.mode.is_empty() {
            tx.mode
        } else {
            w.transaction_mode
        };
        let end_of_file_action = if !tx.end_of_file_action.is_empty() {
            tx.end_of_file_action
        } else {
            w.end_of_file_action
        };
        let compilation_errors = match w.compilation_errors {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => (!s.trim().is_empty()).then_some(s),
            Some(Value::Array(arr)) if arr.is_empty() => None,
            Some(other) => serde_json::to_string(&other).ok(),
        };
        Self {
            id: w.id,
            connection_id: w.connection_id,
            connection_name: w.connection_name,
            target_db_type: w.target_db_type,
            file_name: w.file_name,
            file_path: w.file_path,
            file_size: w.file_size,
            checksum_sha256: w.checksum_sha256,
            detected_charset: w.detected_charset,
            statement_delimiter: w.statement_delimiter,
            transaction_mode,
            end_of_file_action,
            transaction_control_count: tx.transaction_control_count.max(w.transaction_control_count),
            opaque_count: tx.opaque_count.max(w.opaque_count),
            commit_count: tx.commit_count.max(w.commit_count),
            rollback_count: tx.rollback_count.max(w.rollback_count),
            last_commit_index: tx.last_commit_index.or(w.last_commit_index),
            transaction_outcome: tx.outcome.or(w.transaction_outcome),
            status: w.status,
            phase: w.phase,
            processed_bytes: w.processed_bytes,
            statement_total: w.statement_total.unwrap_or(0),
            statement_done: w.statement_done,
            failed_start_line: w.failed_start_line,
            failed_end_line: w.failed_end_line,
            failed_sql: w.failed_sql,
            compilation_errors,
            message: w.message,
            cancel_requested: w.cancel_requested,
            actor: w.actor,
            owner_agent_id: w.owner_agent_id,
            started_at: w.started_at,
            finished_at: w.finished_at,
            created_at: w.created_at,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileExecutionPageWire {
    #[serde(default)]
    items: Vec<FileExecutionWire>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CommandWindowWire {
    job: FileExecutionWire,
    command: Option<SqlCommandJobRecord>,
    #[serde(default)]
    entries: Vec<SqlCommandLogRecord>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TableRowCountWire {
    row_count: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConflictRowWire {
    row: Option<HashMap<String, CellValue>>,
}

fn snippet_payload(req: &SqlSnippetRequest) -> Value {
    let parameters: Option<Vec<Value>> = req
        .parameters_json
        .as_deref()
        .and_then(|s| serde_json::from_str::<Vec<Value>>(s).ok());
    let visibility = req.visibility.as_deref().map(|v| {
        if v.eq_ignore_ascii_case("PRIVATE") {
            "PERSONAL"
        } else {
            v
        }
    });
    json!({
        "name": req.name,
        "description": req.description,
        "sql": req.sql_text,
        "dbType": req.db_type,
        "tags": req.tags,
        "parameters": parameters,
        "visibility": visibility,
    })
}

fn import_format_code(fmt: ImportFormat) -> &'static str {
    match fmt {
        ImportFormat::Csv => "csv",
        ImportFormat::Json => "json",
        ImportFormat::Xlsx => "xlsx",
        ImportFormat::Sql => "sql",
    }
}

fn import_conflict_code(mode: ImportConflictMode) -> &'static str {
    match mode {
        ImportConflictMode::Insert => "INSERT",
        ImportConflictMode::Skip => "SKIP",
        ImportConflictMode::Upsert => "UPSERT",
    }
}

fn script_tx_mode_code(mode: ScriptTransactionMode) -> &'static str {
    match mode {
        ScriptTransactionMode::Autocommit => "AUTOCOMMIT",
        ScriptTransactionMode::Script => "SCRIPT",
    }
}

fn script_eof_code(action: ScriptEofAction) -> &'static str {
    match action {
        ScriptEofAction::Commit => "COMMIT",
        ScriptEofAction::Rollback => "ROLLBACK",
    }
}

// ── 5. SqlApi ────────────────────────────────────────────────────────────────

impl SqlApi for HttpWorkbenchClient {
    fn parse_parameters(&self, sql: String) -> ClientFuture<'_, ZqlResult<Vec<String>>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/sql/parameters")
                .json(&json!({ "sql": sql }))?;
            client.send_json(spec).await
        })
    }

    fn format_sql(
        &self,
        db_type: Option<DbType>,
        sql: String,
        options: SqlFormatOptions,
    ) -> ClientFuture<'_, ZqlResult<String>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/sql/format").json(&json!({
                "sql": sql,
                "dbType": db_type,
                "options": options,
            }))?;
            let wire: FormatSqlWire = client.send_json(spec).await?;
            Ok(wire.sql)
        })
    }

    fn query_page(&self, req: SqlPageRequest) -> ClientFuture<'_, ZqlResult<SqlResult>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/sql/query-page")
                .prod_confirmation(req.production_confirmation.as_deref())
                .json(&json!({
                    "connectionId": req.connection_id,
                    "sql": req.sql,
                    "schemaName": req.schema_name,
                    "offset": req.offset,
                    "pageSize": req.page_size,
                    "query": req.query,
                    "params": req.params,
                    "executionId": req.execution_id,
                    "productionConfirmation": req.production_confirmation,
                }))?;
            client.send_json(spec).await
        })
    }

    fn execute(&self, req: SqlExecuteRequest) -> ClientFuture<'_, ZqlResult<SqlResult>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/sql/execute")
                .prod_confirmation(req.production_confirmation.as_deref())
                .json(&json!({
                    "connectionId": req.connection_id,
                    "sql": req.sql,
                    "schemaName": req.schema_name,
                    "maxRows": req.max_rows,
                    "timeoutSecs": req.timeout_secs,
                    "executionId": req.execution_id,
                    "params": req.params,
                    "productionConfirmation": req.production_confirmation,
                    "unscopedMutationConfirmed": req.unscoped_mutation_confirmed,
                    "includeExtraResultSets": false,
                }))?;
            client.send_json(spec).await
        })
    }

    fn execute_multi(&self, req: SqlExecuteRequest) -> ClientFuture<'_, ZqlResult<MultiSqlResult>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/sql/execute-multi")
                .prod_confirmation(req.production_confirmation.as_deref())
                .json(&json!({
                    "connectionId": req.connection_id,
                    "sql": req.sql,
                    "schemaName": req.schema_name,
                    "maxRows": req.max_rows,
                    "timeoutSecs": req.timeout_secs,
                    "executionId": req.execution_id,
                    "params": req.params,
                    "productionConfirmation": req.production_confirmation,
                    "unscopedMutationConfirmed": req.unscoped_mutation_confirmed,
                }))?;
            client.send_json(spec).await
        })
    }

    fn execute_script(
        &self,
        req: SqlScriptRequest,
    ) -> ClientFuture<'_, ZqlResult<SqlScriptResponse>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/sql/execute-script")
                .prod_confirmation(req.production_confirmation.as_deref())
                .json(&json!({
                    "connectionId": req.connection_id,
                    "sql": req.script,
                    "schemaName": req.schema_name,
                    "delimiter": req.delimiter,
                    "transactionMode": req.transaction_mode,
                    "endOfFileAction": req.end_of_file_action,
                    "maxRows": req.max_rows,
                    "timeoutSecs": req.timeout_secs,
                    "executionId": req.execution_id,
                    "productionConfirmation": req.production_confirmation,
                    "unscopedMutationConfirmed": req.unscoped_mutation_confirmed,
                }))?;
            let wire: ScriptResponseWire = client.send_json(spec).await?;
            let results: Vec<SqlStatementResult> =
                wire.results.into_iter().map(Into::into).collect();
            let metadata_changed = wire.metadata_changed.unwrap_or(false);
            Ok(SqlScriptResponse {
                status: wire.status,
                elapsed_ms: wire.elapsed_ms,
                executed_count: wire.executed_count,
                results,
                metadata_changed,
                transaction_outcome: wire.transaction_outcome,
            })
        })
    }

    fn explain(&self, req: SqlExecuteRequest) -> ClientFuture<'_, ZqlResult<ExplainResponse>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/sql/explain")
                .prod_confirmation(req.production_confirmation.as_deref())
                .json(&json!({
                    "connectionId": req.connection_id,
                    "sql": req.sql,
                    "schemaName": req.schema_name,
                    "maxRows": req.max_rows,
                    "timeoutSecs": req.timeout_secs,
                    "executionId": req.execution_id,
                    "params": req.params,
                    "productionConfirmation": req.production_confirmation,
                }))?;
            let wire: ExplainWire = client.send_json(spec).await?;
            Ok(ExplainResponse {
                result: wire.result,
                insights: wire.insights,
            })
        })
    }

    fn cancel(&self, execution_id: String) -> ClientFuture<'_, ZqlResult<bool>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/sql/cancel")
                .json(&json!({ "executionId": execution_id }))?;
            let wire: OkWire = client.send_json(spec).await?;
            Ok(wire.ok)
        })
    }

    fn begin_transaction(
        &self,
        conn_id: i64,
        schema: Option<String>,
        production_confirmation: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<SqlTransactionInfo>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/sql/transactions")
                .prod_confirmation(production_confirmation.as_deref())
                .json(&json!({
                    "connectionId": conn_id,
                    "schemaName": schema,
                    "productionConfirmation": production_confirmation,
                }))?;
            client.send_json(spec).await
        })
    }

    fn active_transaction(
        &self,
        conn_id: i64,
    ) -> ClientFuture<'_, ZqlResult<Option<SqlTransactionInfo>>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Get, "/api/sql/transactions/active")
                .query("connectionId", conn_id.to_string());
            let wire: ActiveTxWire = client.send_json(spec).await?;
            Ok(wire.transaction)
        })
    }

    fn execute_in_transaction(
        &self,
        tx_id: String,
        req: SqlExecuteRequest,
    ) -> ClientFuture<'_, ZqlResult<SqlTransactionScriptResponse>> {
        let client = self.clone();
        box_client_future(async move {
            let encoded_tx = percent_encode(&tx_id);
            let spec = HttpRequestSpec::new(
                HttpMethod::Post,
                format!("/api/sql/transactions/{encoded_tx}/execute"),
            )
            .json(&json!({
                "sql": req.sql,
                "maxRows": req.max_rows,
                "executionId": req.execution_id,
                "params": req.params,
                "unscopedMutationConfirmed": req.unscoped_mutation_confirmed,
            }))?;
            let wire: TxExecuteWire = client.send_json(spec).await?;
            let results: Vec<SqlStatementResult> =
                wire.results.into_iter().map(Into::into).collect();
            let metadata_changed = wire.metadata_changed.unwrap_or(false);
            Ok(SqlTransactionScriptResponse {
                transaction: wire.transaction,
                status: wire.status,
                elapsed_ms: wire.elapsed_ms,
                executed_count: wire.executed_count,
                results,
                metadata_changed,
            })
        })
    }

    fn query_page_in_transaction(
        &self,
        tx_id: String,
        req: SqlPageRequest,
    ) -> ClientFuture<'_, ZqlResult<SqlResult>> {
        let client = self.clone();
        box_client_future(async move {
            let encoded_tx = percent_encode(&tx_id);
            let spec = HttpRequestSpec::new(
                HttpMethod::Post,
                format!("/api/sql/transactions/{encoded_tx}/query-page"),
            )
            .prod_confirmation(req.production_confirmation.as_deref())
            .json(&json!({
                "sql": req.sql,
                "schemaName": req.schema_name,
                "offset": req.offset,
                "pageSize": req.page_size,
                "query": req.query,
                "executionId": req.execution_id,
                "params": req.params,
                "productionConfirmation": req.production_confirmation,
            }))?;
            client.send_json(spec).await
        })
    }

    fn commit_transaction(&self, tx_id: String) -> ClientFuture<'_, ZqlResult<SqlTransactionInfo>> {
        let client = self.clone();
        box_client_future(async move {
            let encoded_tx = percent_encode(&tx_id);
            client
                .send_json(HttpRequestSpec::new(
                    HttpMethod::Post,
                    format!("/api/sql/transactions/{encoded_tx}/commit"),
                ))
                .await
        })
    }

    fn rollback_transaction(
        &self,
        tx_id: String,
    ) -> ClientFuture<'_, ZqlResult<SqlTransactionInfo>> {
        let client = self.clone();
        box_client_future(async move {
            let encoded_tx = percent_encode(&tx_id);
            client
                .send_json(HttpRequestSpec::new(
                    HttpMethod::Post,
                    format!("/api/sql/transactions/{encoded_tx}/rollback"),
                ))
                .await
        })
    }

    fn list_history(
        &self,
        query: SqlHistoryQuery,
    ) -> ClientFuture<'_, ZqlResult<Vec<SqlHistoryRecord>>> {
        let client = self.clone();
        box_client_future(async move {
            let build_spec = |cid: i64, scope: &str, limit: usize, offset: usize| {
                HttpRequestSpec::new(HttpMethod::Get, "/api/sql/history")
                    .query("connectionId", cid.to_string())
                    .query_opt("keyword", query.keyword.clone())
                    .query_opt("status", query.status.clone())
                    .query_opt("actor", query.actor.clone())
                    .query("limit", limit.max(1).to_string())
                    .query("offset", offset.to_string())
                    .query("scope", scope)
            };

            let mut scope = if client.is_admin_cached() {
                "all"
            } else {
                "mine"
            };

            if let Some(cid) = query.connection_id {
                let limit = query.limit.unwrap_or(100);
                let offset = query.offset.unwrap_or(0);
                let batch: Vec<SqlHistoryRecord> =
                    match client.send_json(build_spec(cid, scope, limit, offset)).await {
                        Ok(v) => v,
                        Err(e) if scope == "all" && e.status == 403 => {
                            client.set_is_admin(Some(false));
                            client
                                .send_json(build_spec(cid, "mine", limit, offset))
                                .await?
                        }
                        Err(e) => return Err(e),
                    };
                return Ok(batch);
            }

            let conn_ids: Vec<i64> = client.list().await?.into_iter().map(|c| c.id).collect();
            let offset = query.offset.unwrap_or(0);
            let limit = query.limit.unwrap_or(100);
            let fetch_limit = limit.saturating_add(offset).max(1);
            let mut rows = Vec::new();
            for cid in conn_ids {
                let batch: Vec<SqlHistoryRecord> =
                    match client.send_json(build_spec(cid, scope, fetch_limit, 0)).await {
                        Ok(v) => v,
                        Err(e) if scope == "all" && e.status == 403 => {
                            client.set_is_admin(Some(false));
                            scope = "mine";
                            match client
                                .send_json(build_spec(cid, "mine", fetch_limit, 0))
                                .await
                            {
                                Ok(v) => v,
                                Err(err) if err.status == 403 => continue,
                                Err(err) => return Err(err),
                            }
                        }
                        Err(e) if e.status == 403 => continue,
                        Err(e) => return Err(e),
                    };
                rows.extend(batch);
            }

            rows.sort_by(|a, b| b.created_at.cmp(&a.created_at).then_with(|| b.id.cmp(&a.id)));
            Ok(rows.into_iter().skip(offset).take(limit).collect())
        })
    }

    fn history_stats(&self, conn_id: Option<i64>) -> ClientFuture<'_, ZqlResult<SqlHistoryStats>> {
        let client = self.clone();
        box_client_future(async move {
            let conn_ids: Vec<i64> = if let Some(cid) = conn_id {
                vec![cid]
            } else {
                client
                    .list()
                    .await?
                    .into_iter()
                    .map(|c| c.id)
                    .collect()
            };

            let mut scope = if client.is_admin_cached() {
                "all"
            } else {
                "mine"
            };
            let mut total_count = 0i64;
            let mut failed_count = 0i64;
            let mut slowest = Vec::new();
            let mut most_failed = Vec::new();

            for cid in conn_ids {
                let build_spec = |sc: &str| {
                    HttpRequestSpec::new(HttpMethod::Get, "/api/sql/history/stats")
                        .query("connectionId", cid.to_string())
                        .query("scope", sc)
                };
                let wire: HistoryStatsWire = match client.send_json(build_spec(scope)).await {
                    Ok(v) => v,
                    Err(e) if scope == "all" && e.status == 403 => {
                        client.set_is_admin(Some(false));
                        scope = "mine";
                        match client.send_json(build_spec("mine")).await {
                            Ok(v) => v,
                            Err(err) if conn_id.is_none() && err.status == 403 => continue,
                            Err(err) => return Err(err),
                        }
                    }
                    Err(e) if conn_id.is_none() && e.status == 403 => continue,
                    Err(e) => return Err(e),
                };
                total_count += wire.summary.total;
                failed_count += wire.summary.failed;
                slowest.extend(wire.slowest);
                for fail in wire.failures {
                    most_failed.push(FailedSqlStat {
                        sql_text: fail.text,
                        fail_count: fail.hits,
                        last_error: None,
                    });
                }
            }

            slowest.sort_by_key(|a| std::cmp::Reverse(a.elapsed_ms));
            slowest.truncate(10);
            most_failed.sort_by_key(|a| std::cmp::Reverse(a.fail_count));
            most_failed.truncate(10);

            Ok(SqlHistoryStats {
                total_count,
                success_count: (total_count - failed_count).max(0),
                failed_count,
                slowest,
                most_failed,
                top_actors: Vec::new(),
            })
        })
    }

    fn list_snippets(
        &self,
        db_type: Option<String>,
        keyword: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<Vec<SqlSnippetRecord>>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Get, "/api/sql-snippets")
                .query_opt("dbType", db_type)
                .query_opt("keyword", keyword);
            client.send_json(spec).await
        })
    }

    fn create_snippet(
        &self,
        req: SqlSnippetRequest,
    ) -> ClientFuture<'_, ZqlResult<SqlSnippetRecord>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/sql-snippets")
                .json(&snippet_payload(&req))?;
            client.send_json(spec).await
        })
    }

    fn update_snippet(
        &self,
        id: i64,
        req: SqlSnippetRequest,
    ) -> ClientFuture<'_, ZqlResult<SqlSnippetRecord>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Put, format!("/api/sql-snippets/{id}"))
                .json(&snippet_payload(&req))?;
            client.send_json(spec).await
        })
    }

    fn delete_snippet(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_empty(HttpRequestSpec::new(
                    HttpMethod::Delete,
                    format!("/api/sql-snippets/{id}"),
                ))
                .await
        })
    }

    fn mark_snippet_used(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_empty(HttpRequestSpec::new(
                    HttpMethod::Post,
                    format!("/api/sql-snippets/{id}/use"),
                ))
                .await
        })
    }

    fn list_file_executions(
        &self,
        conn_id: Option<i64>,
        limit: usize,
    ) -> ClientFuture<'_, ZqlResult<Vec<SqlFileExecutionRecord>>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Get, "/api/sql-file-executions")
                .query_opt_display("connectionId", conn_id)
                .query("page", "0")
                .query("pageSize", limit.clamp(1, 200).to_string());
            let wire: FileExecutionPageWire = client.send_json(spec).await?;
            Ok(wire.items.into_iter().map(Into::into).collect())
        })
    }

    fn get_file_execution(
        &self,
        id: i64,
    ) -> ClientFuture<'_, ZqlResult<SqlFileExecutionRecord>> {
        let client = self.clone();
        box_client_future(async move {
            let wire: FileExecutionWire = client
                .send_json(HttpRequestSpec::new(
                    HttpMethod::Get,
                    format!("/api/sql-file-executions/{id}"),
                ))
                .await?;
            Ok(wire.into())
        })
    }

    fn upload_sql_file(
        &self,
        conn_id: i64,
        schema: Option<String>,
        source: FileSource,
        delimiter: Option<String>,
        transaction_mode: ScriptTransactionMode,
        end_of_file_action: ScriptEofAction,
    ) -> ClientFuture<'_, ZqlResult<SqlFileExecutionRecord>> {
        let client = self.clone();
        box_client_future(async move {
            let (file_name, bytes) = resolve_file_source(source)?;
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/sql-file-executions/uploads")
                .query("connectionId", conn_id.to_string())
                .query("fileName", file_name)
                .query_opt("delimiter", delimiter)
                .query_opt("schemaName", schema)
                .binary(bytes, "application/octet-stream");
            let wire: FileExecutionWire = client.send_json(spec).await?;
            let rec: SqlFileExecutionRecord = wire.into();
            client.remember_sql_file_mode(rec.id, transaction_mode, end_of_file_action);
            Ok(rec)
        })
    }

    fn start_file_execution(
        &self,
        id: i64,
        production_confirmation: Option<String>,
        unscoped_mutation_confirmed: bool,
    ) -> ClientFuture<'_, ZqlResult<SqlFileExecutionRecord>> {
        let client = self.clone();
        box_client_future(async move {
            let (tx_mode, eof_action) = client.peek_sql_file_mode(id);
            let spec = HttpRequestSpec::new(
                HttpMethod::Post,
                format!("/api/sql-file-executions/{id}/start"),
            )
            .prod_confirmation(production_confirmation.as_deref())
            .json(&json!({
                "productionConfirmation": production_confirmation,
                "transactionMode": tx_mode,
                "endOfFileAction": eof_action,
                "unscopedMutationConfirmed": unscoped_mutation_confirmed,
            }))?;
            let wire: FileExecutionWire = client.send_json(spec).await?;
            client.forget_sql_file_mode(id);
            Ok(wire.into())
        })
    }

    fn submit_command_window(
        &self,
        req: CommandWindowRequest,
    ) -> ClientFuture<'_, ZqlResult<CommandWindowView>> {
        let client = self.clone();
        box_client_future(async move {
            let spec =
                HttpRequestSpec::new(HttpMethod::Post, "/api/sql-file-executions/commands")
                    .prod_confirmation(req.production_confirmation.as_deref())
                    .json(&json!({
                        "connectionId": req.connection_id,
                        "script": req.script,
                        "delimiter": req.delimiter,
                        "onError": req.on_error,
                        "productionConfirmation": req.production_confirmation,
                        "unscopedMutationConfirmed": req.unscoped_mutation_confirmed,
                    }))?;
            let wire: CommandWindowWire = client.send_json(spec).await?;
            let execution: SqlFileExecutionRecord = wire.job.into();
            let job = wire.command.unwrap_or(SqlCommandJobRecord {
                job_id: execution.id,
                on_error: "STOP".to_string(),
                failed_count: 0,
                first_failed_index: None,
                log_count: wire.entries.len() as i64,
                log_truncated: false,
            });
            Ok(CommandWindowView {
                execution,
                job,
                logs: wire.entries,
            })
        })
    }

    fn submit_script(
        &self,
        req: ScriptSubmitRequest,
    ) -> ClientFuture<'_, ZqlResult<SqlFileExecutionRecord>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/sql-file-executions/scripts")
                .prod_confirmation(req.production_confirmation.as_deref())
                .json(&json!({
                    "connectionId": req.connection_id,
                    "sql": req.script,
                    "schemaName": req.schema_name,
                    "delimiter": req.delimiter,
                    "transactionMode": script_tx_mode_code(req.transaction_mode),
                    "endOfFileAction": script_eof_code(req.end_of_file_action),
                    "productionConfirmation": req.production_confirmation,
                    "unscopedMutationConfirmed": req.unscoped_mutation_confirmed,
                }))?;
            let wire: FileExecutionWire = client.send_json(spec).await?;
            Ok(wire.into())
        })
    }

    fn command_log(
        &self,
        job_id: i64,
        after_seq: i64,
        limit: usize,
    ) -> ClientFuture<'_, ZqlResult<CommandWindowView>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(
                HttpMethod::Get,
                format!("/api/sql-file-executions/{job_id}/command-log"),
            )
            .query("after", after_seq.max(0).to_string())
            .query("limit", limit.clamp(1, 1000).to_string());
            let wire: CommandWindowWire = client.send_json(spec).await?;
            let execution: SqlFileExecutionRecord = wire.job.into();
            let job = wire.command.unwrap_or(SqlCommandJobRecord {
                job_id,
                on_error: "STOP".to_string(),
                failed_count: 0,
                first_failed_index: None,
                log_count: wire.entries.len() as i64,
                log_truncated: false,
            });
            Ok(CommandWindowView {
                execution,
                job,
                logs: wire.entries,
            })
        })
    }

    fn cancel_file_execution(&self, id: i64) -> ClientFuture<'_, ZqlResult<bool>> {
        let client = self.clone();
        box_client_future(async move {
            let wire: FileExecutionWire = client
                .send_json(HttpRequestSpec::new(
                    HttpMethod::Post,
                    format!("/api/sql-file-executions/{id}/cancel"),
                ))
                .await?;
            let rec: SqlFileExecutionRecord = wire.into();
            Ok(rec.cancel_requested || rec.status.eq_ignore_ascii_case("CANCELLED"))
        })
    }

    fn export_query(
        &self,
        req: QueryExportRequest,
        params: Option<HashMap<String, CellValue>>,
        target: ExportTarget,
    ) -> ClientFuture<'_, ZqlResult<ExportOutcome>> {
        self.export_query_cancellable(req, params, target, None)
    }

    fn export_query_cancellable(
        &self,
        req: QueryExportRequest,
        params: Option<HashMap<String, CellValue>>,
        target: ExportTarget,
        execution_id: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<ExportOutcome>> {
        let client = self.clone();
        box_client_future(async move {
            let fallback = format!("query.{}", req.format.extension());
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/sql/export")
                .prod_confirmation(req.production_confirmation.as_deref())
                .json(&json!({
                    "connectionId": req.connection_id,
                    "sql": req.sql,
                    "format": req.format.extension(),
                    "schemaName": req.schema_name,
                    "targetTable": req.target_table,
                    "params": params,
                    "csvBom": req.csv_bom,
                    "maxRows": req.max_rows,
                    "executionId": execution_id,
                    "productionConfirmation": req.production_confirmation,
                }))?;
            let resp = client.send_raw(spec).await?;
            finalize_export_response(resp, target, &fallback)
        })
    }
}

// ── 6. TableDataApi ──────────────────────────────────────────────────────────

impl TableDataApi for HttpWorkbenchClient {
    fn browse_table(&self, req: TableDataRequest) -> ClientFuture<'_, ZqlResult<TablePage>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/data/table/browse")
                .json(&req)?;
            client.send_json(spec).await
        })
    }

    fn count_rows(
        &self,
        conn_id: i64,
        schema: Option<String>,
        table: String,
        timeout_secs: Option<u64>,
    ) -> ClientFuture<'_, ZqlResult<i64>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Get, "/api/data/count")
                .query("connectionId", conn_id.to_string())
                .query("tableName", table)
                .query_opt("schemaName", schema)
                .query_opt_display("timeoutSecs", timeout_secs);
            let wire: TableRowCountWire = client.send_json(spec).await?;
            Ok(wire.row_count)
        })
    }

    fn preview_changes(
        &self,
        batch: DataChangeBatch,
    ) -> ClientFuture<'_, ZqlResult<DataPreviewResponse>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/data/preview").json(&batch)?;
            client.send_json(spec).await
        })
    }

    fn commit_changes(
        &self,
        batch: DataChangeBatch,
    ) -> ClientFuture<'_, ZqlResult<DataCommitResponse>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/data/commit")
                .prod_confirmation(batch.production_confirmation.as_deref())
                .json(&batch)?;
            client.send_json(spec).await
        })
    }

    fn fetch_conflict_row(
        &self,
        conn_id: i64,
        schema: Option<String>,
        table: String,
        row_locator: String,
    ) -> ClientFuture<'_, ZqlResult<Option<HashMap<String, CellValue>>>> {
        let client = self.clone();
        box_client_future(async move {
            let spec =
                HttpRequestSpec::new(HttpMethod::Post, "/api/data/conflict-row").json(&json!({
                    "connectionId": conn_id,
                    "schemaName": schema,
                    "tableName": table,
                    "rowLocator": row_locator,
                }))?;
            let wire: ConflictRowWire = client.send_json(spec).await?;
            Ok(wire.row)
        })
    }

    fn export_table(
        &self,
        req: TableExportRequest,
        target: ExportTarget,
    ) -> ClientFuture<'_, ZqlResult<ExportOutcome>> {
        let client = self.clone();
        box_client_future(async move {
            let fallback = format!("{}.{}", req.table_name, req.format.extension());
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/data/table/export")
                .prod_confirmation(req.production_confirmation.as_deref())
                .json(&json!({
                    "query": {
                        "connectionId": req.connection_id,
                        "schemaName": req.schema_name,
                        "tableName": req.table_name,
                        "filters": req.query.filters,
                        "sorts": req.query.sorts,
                        "filterLogic": req.query.filter_logic,
                    },
                    "format": req.format.extension(),
                    "csvBom": req.csv_bom,
                    "maxRows": req.max_rows,
                    "productionConfirmation": req.production_confirmation,
                }))?;
            let resp = client.send_raw(spec).await?;
            finalize_export_response(resp, target, &fallback)
        })
    }

    fn preview_import_table(
        &self,
        req: ImportRequest,
    ) -> ClientFuture<'_, ZqlResult<TableImportPreview>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/data/table/import")
                .prod_confirmation(req.production_confirmation.as_deref())
                .json(&json!({
                    "connectionId": req.connection_id,
                    "schemaName": req.schema_name,
                    "tableName": req.table_name,
                    "format": import_format_code(req.format),
                    "conflictMode": req.conflict_mode,
                    "contentBase64": base64::engine::general_purpose::STANDARD.encode(&req.payload),
                    "previewOnly": true,
                    "productionConfirmation": req.production_confirmation,
                }))?;
            client.send_json(spec).await
        })
    }

    fn import_table(&self, req: ImportRequest) -> ClientFuture<'_, ZqlResult<ImportResult>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/data/table/import")
                .prod_confirmation(req.production_confirmation.as_deref())
                .json(&json!({
                    "connectionId": req.connection_id,
                    "schemaName": req.schema_name,
                    "tableName": req.table_name,
                    "format": import_format_code(req.format),
                    "conflictMode": req.conflict_mode,
                    "contentBase64": base64::engine::general_purpose::STANDARD.encode(&req.payload),
                    "previewOnly": false,
                    "productionConfirmation": req.production_confirmation,
                }))?;
            client.send_json(spec).await
        })
    }

    fn upload_import_file(
        &self,
        conn_id: i64,
        schema: Option<String>,
        table: String,
        kind: ImportUploadKind,
        conflict_mode: ImportConflictMode,
        file: FileSource,
    ) -> ClientFuture<'_, ZqlResult<SqlFileExecutionRecord>> {
        let client = self.clone();
        box_client_future(async move {
            let (file_name, bytes) = resolve_file_source(file)?;
            let path = match kind {
                ImportUploadKind::Csv => "/api/sql-file-executions/csv-imports",
                ImportUploadKind::Xlsx => "/api/sql-file-executions/xlsx-imports",
            };
            let spec = HttpRequestSpec::new(HttpMethod::Post, path)
                .query("connectionId", conn_id.to_string())
                .query("tableName", table)
                .query("conflictMode", import_conflict_code(conflict_mode))
                .query("fileName", file_name)
                .query_opt("schemaName", schema)
                .binary(bytes, "application/octet-stream");
            let wire: FileExecutionWire = client.send_json(spec).await?;
            Ok(wire.into())
        })
    }
}
