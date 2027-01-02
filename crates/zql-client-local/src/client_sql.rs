//! `LocalWorkbenchClient` 对 `SqlApi` 与 `TableDataApi` 的实现。

use crate::client::LocalWorkbenchClient;
use crate::i18n::LocalClientMsg;
use crate::runtime::{run_blocking_on_handle, run_on_handle};
use chrono::Utc;
use std::collections::HashMap;
use std::path::PathBuf;
use zql_client::{
    ClientFuture, ExportOutcome, ExportTarget, FileSource, ImportUploadKind, ScriptSubmitRequest,
    SqlApi, TableDataApi, box_client_future,
};
use zql_core::{
    CellValue, CommandWindowRequest, CommandWindowView, DataChangeBatch, DataCommitResponse,
    DataPreviewResponse, DbType, ExplainResponse, ImportConflictMode, ImportFormat, ImportRequest,
    ImportResult, MultiSqlResult, QueryExportRequest, ScriptEofAction, ScriptTransactionMode,
    SqlExecuteRequest, SqlFileExecutionRecord, SqlFormatOptions, SqlHistoryQuery, SqlHistoryRecord,
    SqlHistoryStats, SqlPageRequest, SqlResult, SqlScriptRequest, SqlScriptResponse,
    SqlSnippetRecord, SqlSnippetRequest, SqlTransactionInfo, SqlTransactionScriptResponse,
    TableDataRequest, TableExportRequest, TableImportPreview, TablePage, ZqlError, ZqlResult,
};
use zql_dialects::{SqlFormatter, SqlParameters, SqlSplitter};

impl SqlApi for LocalWorkbenchClient {
    fn parse_parameters(&self, sql: String) -> ClientFuture<'_, ZqlResult<Vec<String>>> {
        box_client_future(async move { Ok(SqlParameters::parse(&sql)) })
    }

    fn format_sql(
        &self,
        db_type: Option<DbType>,
        sql: String,
        options: SqlFormatOptions,
    ) -> ClientFuture<'_, ZqlResult<String>> {
        box_client_future(async move {
            Ok(SqlFormatter::format_with_options(
                &sql,
                db_type.unwrap_or(DbType::PostgreSql),
                &options,
            ))
        })
    }

    fn query_page(&self, mut req: SqlPageRequest) -> ClientFuture<'_, ZqlResult<SqlResult>> {
        let services = self.services.clone();
        if req.actor.is_none() {
            req.actor = Some(self.actor.clone());
        }
        run_on_handle(self.handle.clone(), async move {
            services.engine.sql.query_page(&req).await
        })
    }

    fn execute(&self, mut req: SqlExecuteRequest) -> ClientFuture<'_, ZqlResult<SqlResult>> {
        let services = self.services.clone();
        if req.actor.is_none() {
            req.actor = Some(self.actor.clone());
        }
        run_on_handle(self.handle.clone(), async move {
            services.engine.sql.execute(&req, false).await
        })
    }

    fn execute_multi(
        &self,
        mut req: SqlExecuteRequest,
    ) -> ClientFuture<'_, ZqlResult<MultiSqlResult>> {
        let services = self.services.clone();
        if req.actor.is_none() {
            req.actor = Some(self.actor.clone());
        }
        run_on_handle(self.handle.clone(), async move {
            services.engine.sql.execute_multi(&req, false).await
        })
    }

    fn execute_script(
        &self,
        mut req: SqlScriptRequest,
    ) -> ClientFuture<'_, ZqlResult<SqlScriptResponse>> {
        let services = self.services.clone();
        if req.actor.is_none() {
            req.actor = Some(self.actor.clone());
        }
        run_on_handle(self.handle.clone(), async move {
            services.engine.sql.execute_script(&req).await
        })
    }

    fn explain(&self, mut req: SqlExecuteRequest) -> ClientFuture<'_, ZqlResult<ExplainResponse>> {
        let services = self.services.clone();
        if req.actor.is_none() {
            req.actor = Some(self.actor.clone());
        }
        run_on_handle(self.handle.clone(), async move {
            services.engine.sql.explain(&req).await
        })
    }

    fn cancel(&self, execution_id: String) -> ClientFuture<'_, ZqlResult<bool>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            Ok(services.engine.sql.cancel(&execution_id).await)
        })
    }

    fn begin_transaction(
        &self,
        conn_id: i64,
        schema: Option<String>,
        production_confirmation: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<SqlTransactionInfo>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_on_handle(self.handle.clone(), async move {
            services
                .engine
                .sql
                .begin_transaction(conn_id, schema, &actor, production_confirmation.as_deref())
                .await
        })
    }

    fn active_transaction(
        &self,
        conn_id: i64,
    ) -> ClientFuture<'_, ZqlResult<Option<SqlTransactionInfo>>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_on_handle(self.handle.clone(), async move {
            Ok(services
                .engine
                .sql
                .active_transaction(conn_id, &actor)
                .await)
        })
    }

    fn execute_in_transaction(
        &self,
        tx_id: String,
        req: SqlExecuteRequest,
    ) -> ClientFuture<'_, ZqlResult<SqlTransactionScriptResponse>> {
        let services = self.services.clone();
        let actor = req.actor.unwrap_or_else(|| self.actor.clone());
        run_on_handle(self.handle.clone(), async move {
            services
                .engine
                .sql
                .execute_in_transaction_with_params(
                    &tx_id,
                    &req.sql,
                    req.params.as_ref(),
                    &actor,
                    req.unscoped_mutation_confirmed,
                    req.execution_id.as_deref(),
                    req.max_rows,
                )
                .await
        })
    }

    fn query_page_in_transaction(
        &self,
        tx_id: String,
        mut req: SqlPageRequest,
    ) -> ClientFuture<'_, ZqlResult<SqlResult>> {
        let services = self.services.clone();
        let actor = req.actor.clone().unwrap_or_else(|| self.actor.clone());
        req.actor = Some(actor.clone());
        run_on_handle(self.handle.clone(), async move {
            services
                .engine
                .sql
                .query_page_in_transaction(&tx_id, &req, &actor)
                .await
        })
    }

    fn commit_transaction(&self, tx_id: String) -> ClientFuture<'_, ZqlResult<SqlTransactionInfo>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_on_handle(self.handle.clone(), async move {
            services
                .engine
                .sql
                .finish_transaction(&tx_id, true, &actor)
                .await
        })
    }

    fn rollback_transaction(
        &self,
        tx_id: String,
    ) -> ClientFuture<'_, ZqlResult<SqlTransactionInfo>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_on_handle(self.handle.clone(), async move {
            services
                .engine
                .sql
                .finish_transaction(&tx_id, false, &actor)
                .await
        })
    }

    fn list_history(
        &self,
        query: SqlHistoryQuery,
    ) -> ClientFuture<'_, ZqlResult<Vec<SqlHistoryRecord>>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services.store.list_sql_history(&query)
        })
    }

    fn history_stats(&self, conn_id: Option<i64>) -> ClientFuture<'_, ZqlResult<SqlHistoryStats>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services.store.sql_history_stats(conn_id, 10)
        })
    }

    fn list_snippets(
        &self,
        db_type: Option<String>,
        keyword: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<Vec<SqlSnippetRecord>>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            let mut items = services.store.list_sql_snippets(None, keyword.as_deref())?;
            if let Some(ref db) = db_type
                && !db.trim().is_empty()
            {
                let target = db.trim();
                items.retain(|s| {
                    s.db_type
                        .as_deref()
                        .map(str::trim)
                        .filter(|d| !d.is_empty())
                        .is_none_or(|d| d.eq_ignore_ascii_case(target))
                });
            }
            Ok(items)
        })
    }

    fn create_snippet(
        &self,
        mut req: SqlSnippetRequest,
    ) -> ClientFuture<'_, ZqlResult<SqlSnippetRecord>> {
        let services = self.services.clone();
        if req.actor.is_none() {
            req.actor = Some(self.actor.clone());
        }
        run_blocking_on_handle(self.handle.clone(), move || {
            services.store.create_sql_snippet(&req)
        })
    }

    fn update_snippet(
        &self,
        id: i64,
        mut req: SqlSnippetRequest,
    ) -> ClientFuture<'_, ZqlResult<SqlSnippetRecord>> {
        let services = self.services.clone();
        if req.actor.is_none() {
            req.actor = Some(self.actor.clone());
        }
        run_blocking_on_handle(self.handle.clone(), move || {
            services.store.update_sql_snippet(id, &req)
        })
    }

    fn delete_snippet(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services.store.delete_sql_snippet(id)
        })
    }

    fn mark_snippet_used(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services.store.mark_sql_snippet_used(id)?;
            Ok(())
        })
    }

    fn list_file_executions(
        &self,
        conn_id: Option<i64>,
        limit: usize,
    ) -> ClientFuture<'_, ZqlResult<Vec<SqlFileExecutionRecord>>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services.store.list_sql_file_executions(conn_id, limit)
        })
    }

    fn get_file_execution(
        &self,
        id: i64,
    ) -> ClientFuture<'_, ZqlResult<SqlFileExecutionRecord>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services.store.get_sql_file_execution(id)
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
        let services = self.services.clone();
        let actor = self.actor.clone();
        let sql_file_schemas = self.sql_file_schemas.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            let profile = services.store.get_connection(conn_id)?;
            let dir = services.store.home().sql_files_dir().join("uploads");
            std::fs::create_dir_all(&dir)
                .map_err(|e| ZqlError::internal(format!("Failed to create sql upload dir: {e}")))?;
            let (file_name, dest_path) = match source {
                FileSource::LocalPath(src) => {
                    let fname = src
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("script.sql")
                        .to_string();
                    let dest = dir.join(format!("{}-{fname}", uuid::Uuid::new_v4()));
                    std::fs::copy(&src, &dest).map_err(|e| {
                        ZqlError::internal(format!("Failed to stage SQL file: {e}"))
                    })?;
                    (fname, dest)
                }
                FileSource::Bytes { file_name, bytes } => {
                    let safe_name = PathBuf::from(&file_name)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("script.sql")
                        .to_string();
                    let dest = dir.join(format!("{}-{safe_name}", uuid::Uuid::new_v4()));
                    std::fs::write(&dest, &bytes).map_err(|e| {
                        ZqlError::internal(format!("Failed to write staged SQL file: {e}"))
                    })?;
                    (safe_name, dest)
                }
            };
            let file_size = std::fs::metadata(&dest_path)
                .map(|m| m.len() as i64)
                .unwrap_or(0);
            let (checksum_sha256, detected_charset) =
                zql_ops::sql_file::compute_file_checksum_and_charset(&dest_path)?;
            let tx_mode_str = match transaction_mode {
                ScriptTransactionMode::Autocommit => "AUTOCOMMIT",
                ScriptTransactionMode::Script => "SCRIPT",
            };
            let eof_str = match end_of_file_action {
                ScriptEofAction::Commit => "COMMIT",
                ScriptEofAction::Rollback => "ROLLBACK",
            };
            let rec = SqlFileExecutionRecord {
                connection_id: profile.id,
                connection_name: profile.name,
                target_db_type: profile.db_type.code().to_string(),
                file_name,
                file_path: dest_path.to_string_lossy().to_string(),
                file_size,
                checksum_sha256,
                detected_charset,
                statement_delimiter: delimiter,
                transaction_mode: tx_mode_str.to_string(),
                end_of_file_action: eof_str.to_string(),
                status: "READY".to_string(),
                phase: Some("READY".to_string()),
                actor,
                created_at: Utc::now().to_rfc3339(),
                ..Default::default()
            };
            let created = services.store.create_sql_file_execution(&rec)?;
            if let Some(ns) = schema
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
            {
                sql_file_schemas
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(created.id, ns);
            }
            Ok(created)
        })
    }

    fn start_file_execution(
        &self,
        id: i64,
        production_confirmation: Option<String>,
        unscoped_mutation_confirmed: bool,
    ) -> ClientFuture<'_, ZqlResult<SqlFileExecutionRecord>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        let sql_file_schemas = self.sql_file_schemas.clone();
        run_on_handle(self.handle.clone(), async move {
            let schema = sql_file_schemas
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&id)
                .cloned();
            let res = services
                .ops
                .sql_file
                .execute_existing_in_schema(
                    id,
                    schema.as_deref(),
                    production_confirmation.as_deref(),
                    unscoped_mutation_confirmed,
                    Some(&actor),
                )
                .await;
            if res.is_ok() {
                sql_file_schemas
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&id);
            }
            res
        })
    }

    fn submit_command_window(
        &self,
        mut req: CommandWindowRequest,
    ) -> ClientFuture<'_, ZqlResult<CommandWindowView>> {
        let services = self.services.clone();
        if req.actor.is_none() {
            req.actor = Some(self.actor.clone());
        }
        run_on_handle(self.handle.clone(), async move {
            services.ops.sql_file.run_command_window(&req).await
        })
    }

    fn submit_script(
        &self,
        req: ScriptSubmitRequest,
    ) -> ClientFuture<'_, ZqlResult<SqlFileExecutionRecord>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_on_handle(self.handle.clone(), async move {
            let dir = services.store.home().sql_files_dir().join("scripts");
            tokio::fs::create_dir_all(&dir)
                .await
                .map_err(|e| ZqlError::internal(format!("Failed to create script dir: {e}")))?;
            let fname = req
                .file_name
                .as_deref()
                .and_then(|s| PathBuf::from(s).file_name().map(|n| n.to_string_lossy().to_string()))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "script.sql".to_string());
            let dest = dir.join(format!("{}-{fname}", uuid::Uuid::new_v4()));
            tokio::fs::write(&dest, req.script.as_bytes())
                .await
                .map_err(|e| ZqlError::internal(format!("Failed to stage SQL script: {e}")))?;
            let submit_req = zql_core::SqlFileSubmitRequest {
                schema_name: req.schema_name,
                connection_id: req.connection_id,
                file_name: fname,
                file_path: dest.to_string_lossy().to_string(),
                delimiter: req.delimiter,
                transaction_mode: req.transaction_mode,
                end_of_file_action: req.end_of_file_action,
                production_confirmation: req.production_confirmation,
                unscoped_mutation_confirmed: req.unscoped_mutation_confirmed,
                actor: Some(actor),
            };
            services.ops.sql_file.execute_file(&submit_req).await
        })
    }

    fn command_log(
        &self,
        job_id: i64,
        after_seq: i64,
        limit: usize,
    ) -> ClientFuture<'_, ZqlResult<CommandWindowView>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            let execution = services.store.get_sql_file_execution(job_id)?;
            let job = services.store.sql_command_job(job_id)?.unwrap_or_else(|| {
                zql_core::SqlCommandJobRecord {
                    job_id,
                    on_error: "STOP".to_string(),
                    failed_count: 0,
                    first_failed_index: None,
                    log_count: 0,
                    log_truncated: false,
                }
            });
            let logs = services
                .store
                .list_sql_command_logs(job_id, after_seq, limit.clamp(1, 2_000))?;
            Ok(CommandWindowView {
                execution,
                job,
                logs,
            })
        })
    }

    fn cancel_file_execution(&self, id: i64) -> ClientFuture<'_, ZqlResult<bool>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            let _ = services.store.request_sql_file_cancel(id);
            let mut cancelled = false;
            for prefix in ["sqlfile", "script", "cmd"] {
                if services
                    .ops
                    .coordinator
                    .cancel(&format!("{prefix}:{id}"))
                    .await
                {
                    cancelled = true;
                }
            }
            Ok(cancelled)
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
        mut req: QueryExportRequest,
        params: Option<HashMap<String, CellValue>>,
        target: ExportTarget,
        execution_id: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<ExportOutcome>> {
        let services = self.services.clone();
        if req.actor.is_none() {
            req.actor = Some(self.actor.clone());
        }
        run_on_handle(self.handle.clone(), async move {
            let cancel_guard = execution_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|eid| services.engine.executions.register_guard(eid));
            let cancel = cancel_guard
                .as_ref()
                .map(|g| g.cancel_token())
                .unwrap_or_default();
            match target {
                ExportTarget::LocalFile(path) => {
                    let summary = services
                        .engine
                        .data_edit
                        .export_query_to_file_with_params(&req, params.as_ref(), &path, false, cancel)
                        .await?;
                    Ok(ExportOutcome::SavedToFile { path, summary })
                }
                ExportTarget::BrowserDownload { .. } => {
                    let artifact = services
                        .engine
                        .data_edit
                        .export_bound_query(&req, params.as_ref(), cancel)
                        .await?;
                    Ok(ExportOutcome::Artifact(artifact))
                }
            }
        })
    }
}

// ── 6. TableDataApi ──────────────────────────────────────────────────────────

impl TableDataApi for LocalWorkbenchClient {
    fn browse_table(&self, mut req: TableDataRequest) -> ClientFuture<'_, ZqlResult<TablePage>> {
        let services = self.services.clone();
        if req.actor.is_none() {
            req.actor = Some(self.actor.clone());
        }
        run_on_handle(self.handle.clone(), async move {
            services.engine.data_edit.browse_table(&req).await
        })
    }

    fn count_rows(
        &self,
        conn_id: i64,
        schema: Option<String>,
        table: String,
        timeout_secs: Option<u64>,
    ) -> ClientFuture<'_, ZqlResult<i64>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            services
                .engine
                .data_edit
                .count_rows(conn_id, schema.as_deref(), &table, timeout_secs.unwrap_or(15))
                .await
        })
    }

    fn preview_changes(
        &self,
        mut batch: DataChangeBatch,
    ) -> ClientFuture<'_, ZqlResult<DataPreviewResponse>> {
        let services = self.services.clone();
        if batch.actor.is_none() {
            batch.actor = Some(self.actor.clone());
        }
        run_on_handle(self.handle.clone(), async move {
            services.engine.data_edit.preview_changes(&batch).await
        })
    }

    fn commit_changes(
        &self,
        mut batch: DataChangeBatch,
    ) -> ClientFuture<'_, ZqlResult<DataCommitResponse>> {
        let services = self.services.clone();
        if batch.actor.is_none() {
            batch.actor = Some(self.actor.clone());
        }
        run_on_handle(self.handle.clone(), async move {
            services.engine.data_edit.commit_changes(&batch).await
        })
    }

    fn fetch_conflict_row(
        &self,
        conn_id: i64,
        schema: Option<String>,
        table: String,
        row_locator: String,
    ) -> ClientFuture<'_, ZqlResult<Option<HashMap<String, CellValue>>>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_on_handle(self.handle.clone(), async move {
            services
                .engine
                .data_edit
                .fetch_conflict_row(conn_id, schema.as_deref(), &table, &row_locator, &actor)
                .await
        })
    }

    fn export_table(
        &self,
        mut req: TableExportRequest,
        target: ExportTarget,
    ) -> ClientFuture<'_, ZqlResult<ExportOutcome>> {
        let services = self.services.clone();
        if req.actor.is_none() {
            req.actor = Some(self.actor.clone());
        }
        run_on_handle(self.handle.clone(), async move {
            match target {
                ExportTarget::LocalFile(path) => {
                    let summary = services
                        .engine
                        .data_edit
                        .export_table_to_file(&req, &path)
                        .await?;
                    Ok(ExportOutcome::SavedToFile { path, summary })
                }
                ExportTarget::BrowserDownload { .. } => {
                    let artifact = services.engine.data_edit.export_table(&req).await?;
                    Ok(ExportOutcome::Artifact(artifact))
                }
            }
        })
    }

    fn preview_import_table(
        &self,
        mut req: ImportRequest,
    ) -> ClientFuture<'_, ZqlResult<TableImportPreview>> {
        let services = self.services.clone();
        if req.actor.is_none() {
            req.actor = Some(self.actor.clone());
        }
        run_on_handle(self.handle.clone(), async move {
            let (statements, row_count) = services
                .engine
                .import
                .generate_import_statements(&req)
                .await?;
            let statement_count = statements.len();
            let truncated = statement_count > 50;
            let preview: Vec<String> = statements.into_iter().take(50).collect();
            Ok(TableImportPreview {
                preview_only: true,
                statement_count,
                row_count,
                statements: preview,
                truncated,
            })
        })
    }

    fn import_table(&self, mut req: ImportRequest) -> ClientFuture<'_, ZqlResult<ImportResult>> {
        let services = self.services.clone();
        if req.actor.is_none() {
            req.actor = Some(self.actor.clone());
        }
        run_on_handle(self.handle.clone(), async move {
            services.engine.import.execute_import(&req).await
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
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_on_handle(self.handle.clone(), async move {
            let (file_name, payload) = match file {
                FileSource::LocalPath(p) => {
                    let fname = p
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("import.dat")
                        .to_string();
                    let bytes = tokio::fs::read(&p).await.map_err(|e| {
                        ZqlError::internal(format!("Failed to read import file: {e}"))
                    })?;
                    (fname, bytes)
                }
                FileSource::Bytes { file_name, bytes } => (file_name, bytes),
            };
            let format = match kind {
                ImportUploadKind::Csv => ImportFormat::Csv,
                ImportUploadKind::Xlsx => ImportFormat::Xlsx,
            };
            let import_req = ImportRequest {
                connection_id: conn_id,
                schema_name: schema,
                table_name: table,
                format,
                conflict_mode,
                payload,
                production_confirmation: None,
                actor: Some(actor.clone()),
            };
            let (script, _row_count) = services
                .engine
                .import
                .generate_import_script(&import_req)
                .await?;
            let profile = services.store.get_connection(conn_id)?;
            let spans = SqlSplitter::split(&script, profile.db_type, None);
            if spans.is_empty() {
                return Err(ZqlError::bad_request(
                    LocalClientMsg::NoExecutableStatements.text(),
                ));
            }
            let dir = services.store.home().sql_files_dir().join("import-scripts");
            tokio::fs::create_dir_all(&dir)
                .await
                .map_err(|e| ZqlError::internal(format!("Failed to create import dir: {e}")))?;
            let dest = dir.join(format!("{}-{file_name}.sql", uuid::Uuid::new_v4()));
            tokio::fs::write(&dest, script.as_bytes())
                .await
                .map_err(|e| ZqlError::internal(format!("Failed to stage import script: {e}")))?;
            let file_size = script.len() as i64;
            let checksum_sha256 = zql_core::sha256_hex(script.as_bytes());
            let rec = SqlFileExecutionRecord {
                connection_id: profile.id,
                connection_name: profile.name,
                target_db_type: profile.db_type.code().to_string(),
                file_name: format!("{file_name}.sql"),
                file_path: dest.to_string_lossy().to_string(),
                file_size,
                checksum_sha256,
                detected_charset: "UTF-8".to_string(),
                statement_delimiter: None,
                transaction_mode: "SCRIPT".to_string(),
                end_of_file_action: "COMMIT".to_string(),
                status: "READY".to_string(),
                phase: Some("READY".to_string()),
                statement_total: spans.len() as i64,
                actor,
                created_at: Utc::now().to_rfc3339(),
                ..Default::default()
            };
            match services.store.create_sql_file_execution(&rec) {
                Ok(created) => Ok(created),
                Err(err) => {
                    let _ = tokio::fs::remove_file(&dest).await;
                    Err(err)
                }
            }
        })
    }
}
