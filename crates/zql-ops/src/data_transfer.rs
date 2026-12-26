use crate::coordinator::{BackgroundTaskCoordinator, OperationKind};
use crate::diff::is_binary_or_lob;
use crate::i18n::diff_transfer as i18n;
use crate::i18n::diff_transfer::DiffTransferMsg;
use chrono::Utc;
use zql_core::{
    CellValue, DbType, ErrorCode, ExecutionGuard, ImportConflictMode, StatementKind, ZqlError,
    ZqlResult,
};
use zql_dialects::{DialectRegistry, SqlClassifier};
use zql_engine::{EngineHub, QueryBatch};
use zql_store::{NewAuditEvent, SqlFileExecutionRecord, Store};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::io::{BufWriter, Write};
use std::sync::Arc;
use std::time::Instant;
use uuid::Uuid;

pub const TRANSFER_STREAM_PAGE_SIZE: usize = 1_000;
const ORACLE_TRANSFER_INSERT_ALL_MAX_ROWS: usize = 50;
const ORACLE_TRANSFER_INSERT_ALL_MAX_CELL_BYTES: usize = 4_000;

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DataTransferRequest {
    pub source_connection_id: i64,
    pub source_schema: Option<String>,
    /// Either `source_table` OR `source_sql` (read-only SELECT).
    pub source_table: Option<String>,
    pub source_sql: Option<String>,
    pub target_connection_id: i64,
    pub target_schema: Option<String>,
    pub target_table: String,
    #[serde(default)]
    pub conflict_mode: ImportConflictMode,
    pub source_production_confirmation: Option<String>,
    pub target_production_confirmation: Option<String>,
    pub actor: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DataTransferResult {
    pub rows_transferred: usize,
    pub matched_columns: Vec<String>,
    pub skipped_source_columns: Vec<String>,
    pub elapsed_ms: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DataTransferPreparedTask {
    pub execution: SqlFileExecutionRecord,
    pub rows_staged: usize,
    pub matched_columns: Vec<String>,
    pub skipped_source_columns: Vec<String>,
    pub file_path: String,
    pub file_size: i64,
    pub elapsed_ms: u64,
}

/// Cross-connection streaming data transfer supporting both:
/// - Two-stage streaming SQL file mode (`prepare_transfer` -> staged `SqlFileExecution` task
///   reusing cancellation, progress tracking, and per-connection concurrency gates)
/// - Direct paged streaming mode (`transfer`) preserving `NULL` vs `""` without loading full tables into RAM.
pub struct DataTransferService {
    store: Arc<Store>,
    engine: Arc<EngineHub>,
    dialects: Arc<DialectRegistry>,
    coordinator: Arc<BackgroundTaskCoordinator>,
}

#[derive(Debug)]
struct ColumnMatch {
    matched_indices: Vec<usize>,
    matched_columns: Vec<String>,
    skipped_source_columns: Vec<String>,
}

impl DataTransferService {
    pub fn new(
        store: Arc<Store>,
        engine: Arc<EngineHub>,
        dialects: Arc<DialectRegistry>,
        coordinator: Arc<BackgroundTaskCoordinator>,
    ) -> Self {
        Self {
            store,
            engine,
            dialects,
            coordinator,
        }
    }

    fn resolve_read_sql(
        req: &DataTransferRequest,
        src_db_type: zql_core::DbType,
        src_dialect: &dyn zql_dialects::DatabaseDialect,
        src_detail: Option<&zql_core::ObjectDetail>,
    ) -> ZqlResult<String> {
        if let Some(sql) = req.source_sql.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let trimmed = sql.trim_end_matches(';');
            if !SqlClassifier::is_readonly_query(trimmed, src_db_type) {
                return Err(ZqlError::forbidden(
                    ErrorCode::ReadonlyQueryRequired,
                    DiffTransferMsg::TransferSourceReadonlyRequired.text(),
                ));
            }
            Ok(trimmed.to_string())
        } else if let Some(tbl) = req.source_table.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let q = src_dialect.qualified_name(req.source_schema.as_deref(), tbl);
            let order_cols = build_transfer_order_by_cols(src_dialect, src_detail);
            if order_cols.is_empty() {
                Ok(format!("SELECT * FROM {q}"))
            } else {
                Ok(format!("SELECT * FROM {q} ORDER BY {}", order_cols.join(", ")))
            }
        } else {
            Err(ZqlError::bad_request(
                DiffTransferMsg::TransferSourceMissing.text(),
            ))
        }
    }

    fn match_columns(
        raw_columns: &[zql_core::ResultColumn],
        src_detail: Option<&zql_core::ObjectDetail>,
        dst_detail: &zql_core::ObjectDetail,
    ) -> ZqlResult<ColumnMatch> {
        let src_types: HashMap<String, &str> = src_detail
            .map(|d| {
                d.columns
                    .iter()
                    .map(|c| (c.name.to_lowercase(), c.type_name.as_str()))
                    .collect()
            })
            .unwrap_or_default();
        let dst_types: HashMap<String, &str> = dst_detail
            .columns
            .iter()
            .map(|c| (c.name.to_lowercase(), c.type_name.as_str()))
            .collect();

        for col in raw_columns {
            let lower = col.label.to_lowercase();
            let src_type = col
                .type_name
                .as_deref()
                .filter(|t| !t.trim().is_empty())
                .or_else(|| src_types.get(&lower).copied());
            if src_type.is_some_and(is_binary_or_lob)
                || dst_types.get(&lower).copied().is_some_and(is_binary_or_lob)
            {
                return Err(ZqlError::bad_request(
                    i18n::format_transfer_binary_col_unsupported(&col.label),
                ));
            }
        }
        let dst_col_set: HashSet<String> = dst_detail
            .columns
            .iter()
            .map(|c| c.name.to_lowercase())
            .collect();
        let mut matched_indices = Vec::new();
        let mut matched_columns = Vec::new();
        let mut skipped_source_columns = Vec::new();
        for (i, col) in raw_columns.iter().enumerate() {
            if dst_col_set.contains(&col.label.to_lowercase()) {
                matched_indices.push(i);
                matched_columns.push(col.label.clone());
            } else {
                skipped_source_columns.push(col.label.clone());
            }
        }
        if matched_columns.is_empty() {
            return Err(ZqlError::bad_request(
                DiffTransferMsg::TransferNoMatchingColumns.text(),
            ));
        }
        Ok(ColumnMatch {
            matched_indices,
            matched_columns,
            skipped_source_columns,
        })
    }

    fn format_insert_batch(
        dst_dialect: &dyn zql_dialects::DatabaseDialect,
        conflict: &zql_dialects::ImportConflictStyle,
        dst_qualified: &str,
        col_list: &str,
        matched_indices: &[usize],
        chunk: &[Vec<CellValue>],
    ) -> String {
        let format_row_tuple = |row: &Vec<CellValue>| -> String {
            let vals = matched_indices
                .iter()
                .map(|&idx| {
                    let val = row.get(idx).unwrap_or(&CellValue::Null);
                    // Portable boolean encoding `'1'` / `'0'` accepted by MySQL/PG/MSSQL/Oracle/SQLite
                    match val {
                        CellValue::Bool(b) => {
                            if *b {
                                "'1'".into()
                            } else {
                                "'0'".into()
                            }
                        }
                        other => dst_dialect.script_literal(other),
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            format!("({vals})")
        };

        if !dst_dialect.supports_multi_row_values()
            && dst_dialect.supports_insert_all()
            && conflict.conflict_clause.is_empty()
            && conflict.insert_keyword.eq_ignore_ascii_case("INSERT INTO")
            && chunk.len() > 1
        {
            let mut sql = String::with_capacity(chunk.len() * 128 + 32);
            sql.push_str("INSERT ALL");
            for row in chunk {
                sql.push_str(" INTO ");
                sql.push_str(dst_qualified);
                sql.push_str(" (");
                sql.push_str(col_list);
                sql.push_str(") VALUES ");
                sql.push_str(&format_row_tuple(row));
            }
            sql.push_str(" SELECT 1 FROM DUAL");
            return sql;
        }

        let tuples: Vec<String> = chunk.iter().map(format_row_tuple).collect();
        let suffix = if conflict.conflict_clause.is_empty() {
            String::new()
        } else {
            format!(" {}", conflict.conflict_clause)
        };
        format!(
            "{} {dst_qualified} ({col_list}) {} {}{suffix}",
            conflict.insert_keyword,
            conflict.values_keyword,
            tuples.join(", ")
        )
    }

    fn effective_batch_chunks<'a>(
        dst_dialect: &dyn zql_dialects::DatabaseDialect,
        conflict: &zql_dialects::ImportConflictStyle,
        matched_indices: &[usize],
        rows: &'a [Vec<CellValue>],
    ) -> Vec<&'a [Vec<CellValue>]> {
        if dst_dialect.supports_multi_row_values() {
            return rows.chunks(100).collect();
        }
        let can_insert_all = dst_dialect.supports_insert_all()
            && conflict.conflict_clause.is_empty()
            && conflict.insert_keyword.eq_ignore_ascii_case("INSERT INTO");
        if !can_insert_all {
            return rows.chunks(1).collect();
        }
        let mut out = Vec::new();
        let mut start = 0usize;
        while start < rows.len() {
            let row_has_lob = |r: &Vec<CellValue>| {
                matched_indices.iter().any(|&i| {
                    matches!(
                        r.get(i),
                        Some(CellValue::String(s)) if s.len() > ORACLE_TRANSFER_INSERT_ALL_MAX_CELL_BYTES
                    )
                })
            };
            if row_has_lob(&rows[start]) {
                out.push(&rows[start..start + 1]);
                start += 1;
                continue;
            }
            let mut end = start + 1;
            while end < rows.len()
                && end - start < ORACLE_TRANSFER_INSERT_ALL_MAX_ROWS
                && !row_has_lob(&rows[end])
            {
                end += 1;
            }
            out.push(&rows[start..end]);
            start = end;
        }
        out
    }

    /// Stage 1 of two-stage streaming transfer: streams rows page-by-page from source into a
    /// target-dialect `.sql` script on disk (atomic `.part` -> `.sql`) and registers it as a
    /// `SqlFileExecution` (`READY`) task so execution reuses cancellation, progress & concurrency gates.
    pub async fn prepare_transfer(
        &self,
        req: &DataTransferRequest,
    ) -> ZqlResult<DataTransferPreparedTask> {
        let src_profile = self.store.get_connection(req.source_connection_id)?;
        let dst_profile = self.store.get_connection(req.target_connection_id)?;

        ExecutionGuard::check_production(&src_profile, req.source_production_confirmation.as_deref())?;
        ExecutionGuard::check_execution(
            &dst_profile,
            StatementKind::Mutation,
            req.target_production_confirmation.as_deref(),
            &[],
            true,
        )?;

        let src_dialect = self
            .dialects
            .dialect_for(src_profile.db_type, &src_profile.jdbc_url);
        let dst_dialect = self
            .dialects
            .dialect_for(dst_profile.db_type, &dst_profile.jdbc_url);
        let src_detail = if req.source_sql.as_deref().map(str::trim).is_none_or(str::is_empty)
            && let Some(tbl) = req.source_table.as_deref().map(str::trim).filter(|s| !s.is_empty())
        {
            self.engine
                .metadata
                .object_detail(src_profile.id, req.source_schema.as_deref(), tbl)
                .await
                .ok()
        } else {
            None
        };
        let read_sql = Self::resolve_read_sql(
            req,
            src_profile.db_type,
            src_dialect.as_ref(),
            src_detail.as_ref(),
        )?;
        let dst_detail = self
            .engine
            .metadata
            .object_detail(dst_profile.id, req.target_schema.as_deref(), &req.target_table)
            .await?;

        let op_id = format!(
            "transfer:prepare:{}:{}:{}",
            src_profile.id,
            dst_profile.id,
            Utc::now().timestamp_millis()
        );
        let op_guard = self
            .coordinator
            .register_guarded_for_connections(
                &op_id,
                OperationKind::DataTransfer,
                Some(dst_profile.id),
                &[src_profile.id],
                i18n::format_transfer_prepare_title(&req.target_table),
                100,
            )
            .await?;
        let cancel = op_guard.cancel_token();
        let started = Instant::now();

        let sql_dir = self.store.home().sql_files_dir();
        std::fs::create_dir_all(&sql_dir)
            .map_err(|e| ZqlError::internal(i18n::format_transfer_create_dir_failed(e)))?;
        let file_name = format!(
            "transfer_{}_to_{}_{}.sql",
            src_profile.id,
            dst_profile.id,
            Uuid::new_v4()
        );
        let final_path = sql_dir.join(&file_name);
        let part_path = sql_dir.join(format!(".{file_name}.part"));

        let stage_res: ZqlResult<(usize, i64, i64, String, ColumnMatch)> = async {
            let part_owned = part_path.clone();
            let final_owned = final_path.clone();
            let (chunk_tx, mut chunk_rx) = tokio::sync::mpsc::channel::<String>(8);
            let (commit_tx, commit_rx) = tokio::sync::oneshot::channel::<bool>();
            let locale = zql_core::i18n::current_locale();
            let writer_handle = tokio::task::spawn_blocking(move || -> ZqlResult<(i64, String)> {
                zql_core::i18n::with_locale(locale, || {
                    let file = std::fs::File::create(&part_owned).map_err(|e| {
                        ZqlError::internal(i18n::format_transfer_create_staging_failed(e))
                    })?;
                    let mut writer = BufWriter::with_capacity(256 * 1024, file);
                    let mut hasher = Sha256::new();
                    let mut total_bytes: i64 = 0;
                    while let Some(chunk) = chunk_rx.blocking_recv() {
                        let bytes = chunk.as_bytes();
                        writer.write_all(bytes).map_err(|e| {
                            ZqlError::internal(i18n::format_transfer_write_script_failed(e))
                        })?;
                        hasher.update(bytes);
                        total_bytes += bytes.len() as i64;
                    }
                    if commit_rx.blocking_recv().unwrap_or(false) {
                        writer.flush().map_err(|e| {
                            ZqlError::internal(i18n::format_transfer_flush_script_failed(e))
                        })?;
                        drop(writer);
                        std::fs::rename(&part_owned, &final_owned).map_err(|e| {
                            ZqlError::internal(i18n::format_transfer_publish_script_failed(e))
                        })?;
                    }
                    Ok((total_bytes, format!("{:x}", hasher.finalize())))
                })
            });

            let send_chunk = |tx: &tokio::sync::mpsc::Sender<String>, text: String| {
                let tx = tx.clone();
                async move {
                    tx.send(text).await.map_err(|_| {
                        ZqlError::internal(i18n::format_transfer_write_script_failed("writer closed"))
                    })
                }
            };

            let stream_outcome: ZqlResult<(usize, i64, ColumnMatch)> = async {
                send_chunk(
                    &chunk_tx,
                    format!(
                        "-- ZQL Streaming Data Transfer\n-- Source: {} -> Target: {} ({})\n\n",
                        src_profile.name.replace(['\r', '\n'], " "),
                        dst_profile.name.replace(['\r', '\n'], " "),
                        dst_detail.name.replace(['\r', '\n'], " ")
                    ),
                )
                .await?;

                let dst_qualified =
                    dst_dialect.qualified_name(req.target_schema.as_deref(), &dst_detail.name);
                let sep = dst_dialect.script_statement_separator();
                let src_pooled = self.engine.pools.borrow(src_profile.id).await?;

                let (batch_tx, mut batch_rx) = tokio::sync::mpsc::channel::<QueryBatch>(4);
                let producer = src_pooled.session().query_batches(
                    &read_sql,
                    &[],
                    0,
                    TRANSFER_STREAM_PAGE_SIZE,
                    1800,
                    cancel.clone(),
                    batch_tx,
                );
                let consumer = async {
                    let mut rows_staged = 0usize;
                    let mut stmt_count = 0i64;
                    let mut col_match: Option<ColumnMatch> = None;
                    let mut col_list = String::new();
                    let mut conflict: Option<zql_dialects::ImportConflictStyle> = None;

                    while let Some(batch) = batch_rx.recv().await {
                        if cancel.is_cancelled() {
                            return Err(ZqlError::new(
                                409,
                                ErrorCode::SqlCancelled,
                                DiffTransferMsg::TransferPrepareCancelled.text(),
                            ));
                        }
                        if col_match.is_none() {
                            let matched = Self::match_columns(
                                &batch.columns,
                                src_detail.as_ref(),
                                &dst_detail,
                            )?;
                            let c = dst_dialect
                                .import_conflict_style(
                                    req.conflict_mode,
                                    &matched.matched_columns,
                                    &dst_detail.primary_keys,
                                )
                                .ok_or_else(|| {
                                    ZqlError::bad_request(
                                        i18n::format_transfer_conflict_mode_unsupported(
                                            dst_profile.db_type.label(),
                                            req.conflict_mode,
                                        ),
                                    )
                                })?;
                            col_list = matched
                                .matched_columns
                                .iter()
                                .map(|col| dst_dialect.quote_identifier(col))
                                .collect::<Vec<_>>()
                                .join(", ");
                            conflict = Some(c);
                            col_match = Some(matched);
                        }
                        let matched_ref = col_match.as_ref().unwrap();
                        let conflict_ref = conflict.as_ref().unwrap();
                        let mut out_buf = String::with_capacity(64 * 1024);
                        for chunk in Self::effective_batch_chunks(
                            dst_dialect.as_ref(),
                            conflict_ref,
                            &matched_ref.matched_indices,
                            &batch.rows,
                        ) {
                            let stmt = Self::format_insert_batch(
                                dst_dialect.as_ref(),
                                conflict_ref,
                                &dst_qualified,
                                &col_list,
                                &matched_ref.matched_indices,
                                chunk,
                            );
                            out_buf.push_str(&stmt);
                            out_buf.push_str(sep);
                            out_buf.push('\n');
                            stmt_count += 1;
                            if out_buf.len() >= 128 * 1024 {
                                send_chunk(
                                    &chunk_tx,
                                    std::mem::replace(&mut out_buf, String::with_capacity(64 * 1024)),
                                )
                                .await?;
                            }
                        }
                        if !out_buf.is_empty() {
                            send_chunk(&chunk_tx, out_buf).await?;
                        }
                        rows_staged += batch.rows.len();
                        op_guard
                            .update_progress(Some("STAGING"), rows_staged as u64, None)
                            .await;
                    }
                    Ok::<_, ZqlError>((rows_staged, stmt_count, col_match))
                };

                let (prod_res, cons_res) = tokio::join!(producer, consumer);
                let (rows_staged, stmt_count, mut col_match) = cons_res?;
                let summary = prod_res?;
                if col_match.is_none() && !summary.columns.is_empty() {
                    let matched =
                        Self::match_columns(&summary.columns, src_detail.as_ref(), &dst_detail)?;
                    let _ = dst_dialect
                        .import_conflict_style(
                            req.conflict_mode,
                            &matched.matched_columns,
                            &dst_detail.primary_keys,
                        )
                        .ok_or_else(|| {
                            ZqlError::bad_request(i18n::format_transfer_conflict_mode_unsupported(
                                dst_profile.db_type.label(),
                                req.conflict_mode,
                            ))
                        })?;
                    col_match = Some(matched);
                }
                let matched = col_match.unwrap_or(ColumnMatch {
                    matched_indices: Vec::new(),
                    matched_columns: Vec::new(),
                    skipped_source_columns: Vec::new(),
                });
                Ok((rows_staged, stmt_count, matched))
            }
            .await;

            let ok_flag = stream_outcome.is_ok();
            drop(chunk_tx);
            let _ = commit_tx.send(ok_flag);
            let writer_res = writer_handle
                .await
                .map_err(|e| ZqlError::internal(i18n::format_transfer_write_script_failed(e)))?;

            let (rows_staged, stmt_count, matched) = stream_outcome?;
            let (total_bytes, checksum) = writer_res?;
            Ok((rows_staged, stmt_count, total_bytes, checksum, matched))
        }
        .await;

        let (rows_staged, stmt_count, file_size, checksum, matched) = match stage_res {
            Ok(v) => v,
            Err(err) => {
                let _ = std::fs::remove_file(&part_path);
                let _ = std::fs::remove_file(&final_path);
                op_guard.finish();
                return Err(err);
            }
        };

        let actor = req.actor.as_deref().unwrap_or("desktop");
        let now = Utc::now().to_rfc3339();
        let execution = self.store.create_sql_file_execution(&SqlFileExecutionRecord {
            id: 0,
            connection_id: dst_profile.id,
            connection_name: dst_profile.name.clone(),
            target_db_type: dst_profile.db_type.code().into(),
            file_name,
            file_path: final_path.display().to_string(),
            file_size,
            checksum_sha256: checksum,
            detected_charset: "UTF-8".into(),
            statement_delimiter: None,
            transaction_mode: if dst_dialect.supports_transactions() {
                "SCRIPT"
            } else {
                "AUTOCOMMIT"
            }
            .into(),
            end_of_file_action: "COMMIT".into(),
            transaction_control_count: 0,
            opaque_count: 0,
            commit_count: 0,
            rollback_count: 0,
            last_commit_index: None,
            transaction_outcome: None,
            status: "READY".into(),
            phase: Some("READY".into()),
            processed_bytes: 0,
            statement_total: stmt_count,
            statement_done: 0,
            failed_start_line: None,
            failed_end_line: None,
            failed_sql: None,
            compilation_errors: None,
            message: Some(i18n::format_transfer_prepared_message(
                rows_staged,
                stmt_count,
            )),
            cancel_requested: false,
            actor: actor.into(),
            owner_agent_id: None,
            started_at: None,
            finished_at: None,
            created_at: now,
        })?;
        op_guard.finish();

        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "DATA_TRANSFER_READ".into(),
            connection_id: Some(src_profile.id),
            target: Some(format!(
                "connection:{} -> connection:{}",
                src_profile.id, dst_profile.id
            )),
            detail: Some(format!(
                "rows={rows_staged}, targetTable={}, executionId={}",
                req.target_table, execution.id
            )),
            ..Default::default()
        });
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "DATA_TRANSFER_PREPARE".into(),
            connection_id: Some(dst_profile.id),
            target: Some(format!(
                "connection:{} table:{}",
                dst_profile.id, req.target_table
            )),
            detail: Some(format!(
                "fromConnection={}, rows={rows_staged}, executionId={}",
                src_profile.id, execution.id
            )),
            ..Default::default()
        });

        Ok(DataTransferPreparedTask {
            execution,
            rows_staged,
            matched_columns: matched.matched_columns,
            skipped_source_columns: matched.skipped_source_columns,
            file_path: final_path.display().to_string(),
            file_size,
            elapsed_ms: started.elapsed().as_millis() as u64,
        })
    }

    /// Direct paged streaming transfer (backward-compatible synchronous-style API that never loads
    /// the entire source table into RAM at once).
    pub async fn transfer(&self, req: &DataTransferRequest) -> ZqlResult<DataTransferResult> {
        let src_profile = self.store.get_connection(req.source_connection_id)?;
        let dst_profile = self.store.get_connection(req.target_connection_id)?;

        // Enforce safety gates on BOTH source (read/export) and target (write)
        ExecutionGuard::check_production(&src_profile, req.source_production_confirmation.as_deref())?;
        ExecutionGuard::check_execution(
            &dst_profile,
            StatementKind::Mutation,
            req.target_production_confirmation.as_deref(),
            &[],
            true,
        )?;

        let src_dialect = self
            .dialects
            .dialect_for(src_profile.db_type, &src_profile.jdbc_url);
        let dst_dialect = self
            .dialects
            .dialect_for(dst_profile.db_type, &dst_profile.jdbc_url);
        let src_detail = if req.source_sql.as_deref().map(str::trim).is_none_or(str::is_empty)
            && let Some(tbl) = req.source_table.as_deref().map(str::trim).filter(|s| !s.is_empty())
        {
            self.engine
                .metadata
                .object_detail(src_profile.id, req.source_schema.as_deref(), tbl)
                .await
                .ok()
        } else {
            None
        };
        let read_sql = Self::resolve_read_sql(
            req,
            src_profile.db_type,
            src_dialect.as_ref(),
            src_detail.as_ref(),
        )?;

        let dst_detail = self
            .engine
            .metadata
            .object_detail(dst_profile.id, req.target_schema.as_deref(), &req.target_table)
            .await?;

        let op_id = format!(
            "transfer:{}:{}:{}",
            src_profile.id,
            dst_profile.id,
            Utc::now().timestamp_millis()
        );
        let op_guard = self
            .coordinator
            .register_guarded_for_connections(
                &op_id,
                OperationKind::DataTransfer,
                Some(dst_profile.id),
                &[src_profile.id],
                i18n::format_transfer_title(&req.target_table),
                100,
            )
            .await?;
        let cancel = op_guard.cancel_token();
        let started = Instant::now();

        let dst_qualified =
            dst_dialect.qualified_name(req.target_schema.as_deref(), &dst_detail.name);

        let same_sqlite_db = src_profile.db_type == DbType::Sqlite
            && dst_profile.db_type == DbType::Sqlite
            && (src_profile.id == dst_profile.id || src_profile.jdbc_url == dst_profile.jdbc_url);

        let (dst_session, _tunnel) = self.engine.pools.open_dedicated(dst_profile.id).await?;
        let use_tx = dst_dialect.supports_transactions();
        if use_tx {
            dst_session.begin_transaction().await?;
        }

        let mut done = 0usize;
        let mut col_match: Option<ColumnMatch> = None;

        let transfer_res: ZqlResult<()> = async {
            let mut col_list = String::new();
            let mut conflict: Option<zql_dialects::ImportConflictStyle> = None;

            if same_sqlite_db {
                // Same SQLite file: finish each read chunk before writing so rollback-journal
                // SHARED read locks never conflict with the dedicated writer's COMMIT lock.
                let mut offset = 0usize;
                loop {
                    if cancel.is_cancelled() {
                        return Err(ZqlError::new(
                            409,
                            ErrorCode::SqlCancelled,
                            DiffTransferMsg::TransferCancelled.text(),
                        ));
                    }
                    let page_sql =
                        src_dialect.page_query(&read_sql, TRANSFER_STREAM_PAGE_SIZE, offset);
                    let mut qr = {
                        let src_pooled = self.engine.pools.borrow(src_profile.id).await?;
                        src_pooled
                            .session()
                            .execute_query(
                                &page_sql,
                                &[],
                                TRANSFER_STREAM_PAGE_SIZE,
                                300,
                                cancel.clone(),
                            )
                            .await?
                    };
                    crate::strip_pagination_helper_column(&mut qr, src_dialect.as_ref());
                    if col_match.is_none() {
                        let matched =
                            Self::match_columns(&qr.columns, src_detail.as_ref(), &dst_detail)?;
                        let c = dst_dialect
                            .import_conflict_style(
                                req.conflict_mode,
                                &matched.matched_columns,
                                &dst_detail.primary_keys,
                            )
                            .ok_or_else(|| {
                                ZqlError::bad_request(
                                    i18n::format_transfer_conflict_mode_unsupported(
                                        dst_profile.db_type.label(),
                                        req.conflict_mode,
                                    ),
                                )
                            })?;
                        col_list = matched
                            .matched_columns
                            .iter()
                            .map(|col| dst_dialect.quote_identifier(col))
                            .collect::<Vec<_>>()
                            .join(", ");
                        conflict = Some(c);
                        col_match = Some(matched);
                    }
                    let page_len = qr.rows.len();
                    if page_len == 0 {
                        break;
                    }
                    let matched_ref = col_match.as_ref().unwrap();
                    let conflict_ref = conflict.as_ref().unwrap();
                    let page_rows = qr.rows.into_vec_rows();
                    for chunk in Self::effective_batch_chunks(
                        dst_dialect.as_ref(),
                        conflict_ref,
                        &matched_ref.matched_indices,
                        &page_rows,
                    ) {
                        if cancel.is_cancelled() {
                            return Err(ZqlError::new(
                                409,
                                ErrorCode::SqlCancelled,
                                DiffTransferMsg::TransferCancelled.text(),
                            ));
                        }
                        let stmt = Self::format_insert_batch(
                            dst_dialect.as_ref(),
                            conflict_ref,
                            &dst_qualified,
                            &col_list,
                            &matched_ref.matched_indices,
                            chunk,
                        );
                        dst_session
                            .execute_update(&stmt, &[], 300, cancel.clone())
                            .await?;
                        done += chunk.len();
                        op_guard
                            .update_progress(Some("WRITING"), done as u64, None)
                            .await;
                    }
                    if page_len < TRANSFER_STREAM_PAGE_SIZE {
                        break;
                    }
                    offset += page_len;
                }
            } else {
                let src_pooled = self.engine.pools.borrow(src_profile.id).await?;
                let (batch_tx, mut batch_rx) = tokio::sync::mpsc::channel::<QueryBatch>(4);
                let producer = src_pooled.session().query_batches(
                    &read_sql,
                    &[],
                    0,
                    TRANSFER_STREAM_PAGE_SIZE,
                    1800,
                    cancel.clone(),
                    batch_tx,
                );
                let consumer = async {
                    while let Some(batch) = batch_rx.recv().await {
                        if cancel.is_cancelled() {
                            drop(batch_rx);
                            return Err(ZqlError::new(
                                409,
                                ErrorCode::SqlCancelled,
                                DiffTransferMsg::TransferCancelled.text(),
                            ));
                        }
                        if col_match.is_none() {
                            let matched = match Self::match_columns(
                                &batch.columns,
                                src_detail.as_ref(),
                                &dst_detail,
                            ) {
                                Ok(m) => m,
                                Err(err) => {
                                    drop(batch_rx);
                                    return Err(err);
                                }
                            };
                            let c = match dst_dialect.import_conflict_style(
                                req.conflict_mode,
                                &matched.matched_columns,
                                &dst_detail.primary_keys,
                            ) {
                                Some(c) => c,
                                None => {
                                    drop(batch_rx);
                                    return Err(ZqlError::bad_request(
                                        i18n::format_transfer_conflict_mode_unsupported(
                                            dst_profile.db_type.label(),
                                            req.conflict_mode,
                                        ),
                                    ));
                                }
                            };
                            col_list = matched
                                .matched_columns
                                .iter()
                                .map(|col| dst_dialect.quote_identifier(col))
                                .collect::<Vec<_>>()
                                .join(", ");
                            conflict = Some(c);
                            col_match = Some(matched);
                        }
                        let matched_ref = col_match.as_ref().unwrap();
                        let conflict_ref = conflict.as_ref().unwrap();
                        for chunk in Self::effective_batch_chunks(
                            dst_dialect.as_ref(),
                            conflict_ref,
                            &matched_ref.matched_indices,
                            &batch.rows,
                        ) {
                            if cancel.is_cancelled() {
                                drop(batch_rx);
                                return Err(ZqlError::new(
                                    409,
                                    ErrorCode::SqlCancelled,
                                    DiffTransferMsg::TransferCancelled.text(),
                                ));
                            }
                            let stmt = Self::format_insert_batch(
                                dst_dialect.as_ref(),
                                conflict_ref,
                                &dst_qualified,
                                &col_list,
                                &matched_ref.matched_indices,
                                chunk,
                            );
                            if let Err(err) = dst_session
                                .execute_update(&stmt, &[], 300, cancel.clone())
                                .await
                            {
                                drop(batch_rx);
                                return Err(err);
                            }
                            done += chunk.len();
                            op_guard
                                .update_progress(Some("WRITING"), done as u64, None)
                                .await;
                        }
                    }
                    Ok::<_, ZqlError>(())
                };

                let (prod_res, cons_res) = tokio::join!(producer, consumer);
                cons_res?;
                let summary = prod_res?;
                if col_match.is_none() && !summary.columns.is_empty() {
                    let matched =
                        Self::match_columns(&summary.columns, src_detail.as_ref(), &dst_detail)?;
                    let _ = dst_dialect
                        .import_conflict_style(
                            req.conflict_mode,
                            &matched.matched_columns,
                            &dst_detail.primary_keys,
                        )
                        .ok_or_else(|| {
                            ZqlError::bad_request(i18n::format_transfer_conflict_mode_unsupported(
                                dst_profile.db_type.label(),
                                req.conflict_mode,
                            ))
                        })?;
                    col_match = Some(matched);
                }
            }
            if use_tx {
                dst_session.commit_transaction().await?;
            }
            Ok(())
        }
        .await;

        if let Err(err) = transfer_res {
            if use_tx {
                let _ = dst_session.rollback_transaction().await;
            }
            op_guard.finish();
            return Err(err);
        }
        op_guard.finish();

        // Audit on BOTH source (`DATA_TRANSFER_READ`) and target (`DATA_TRANSFER_PREPARE`)!
        let actor = req.actor.as_deref().unwrap_or("desktop");
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "DATA_TRANSFER_READ".into(),
            connection_id: Some(src_profile.id),
            target: Some(format!(
                "connection:{} -> connection:{}",
                src_profile.id, dst_profile.id
            )),
            detail: Some(format!("rows={done}, targetTable={}", req.target_table)),
            ..Default::default()
        });
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "DATA_TRANSFER_PREPARE".into(),
            connection_id: Some(dst_profile.id),
            target: Some(format!(
                "connection:{} table:{}",
                dst_profile.id, req.target_table
            )),
            detail: Some(format!("fromConnection={}, rows={done}", src_profile.id)),
            ..Default::default()
        });

        let matched = col_match.unwrap_or(ColumnMatch {
            matched_indices: Vec::new(),
            matched_columns: Vec::new(),
            skipped_source_columns: Vec::new(),
        });

        Ok(DataTransferResult {
            rows_transferred: done,
            matched_columns: matched.matched_columns,
            skipped_source_columns: matched.skipped_source_columns,
            elapsed_ms: started.elapsed().as_millis() as u64,
        })
    }
}

fn build_transfer_order_by_cols(
    dialect: &dyn zql_dialects::DatabaseDialect,
    detail: Option<&zql_core::ObjectDetail>,
) -> Vec<String> {
    let Some(d) = detail else {
        return Vec::new();
    };
    if !d.primary_keys.is_empty() {
        return d
            .primary_keys
            .iter()
            .map(|c| dialect.quote_identifier(c))
            .collect();
    }
    let pk_cols: Vec<String> = d
        .columns
        .iter()
        .filter(|c| c.primary_key)
        .map(|c| dialect.quote_identifier(&c.name))
        .collect();
    if !pk_cols.is_empty() {
        return pk_cols;
    }
    d.columns
        .iter()
        .filter(|c| !is_binary_or_lob(&c.type_name))
        .map(|c| dialect.quote_identifier(&c.name))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use zql_core::{ColumnInfo, DbType, ObjectDetail, ResultColumn};
    use zql_dialects::DialectRegistry;

    fn sample_detail(cols: Vec<(&str, &str, bool)>, pks: Vec<&str>) -> ObjectDetail {
        ObjectDetail {
            schema_name: None,
            name: "items".into(),
            object_type: "TABLE".into(),
            remarks: None,
            columns: cols
                .into_iter()
                .map(|(n, t, pk)| ColumnInfo {
                    name: n.into(),
                    type_name: t.into(),
                    column_size: None,
                    decimal_digits: None,
                    nullable: !pk,
                    primary_key: pk,
                    auto_increment: false,
                    default_value: None,
                    extra: None,
                    remarks: None,
                })
                .collect(),
            primary_keys: pks.into_iter().map(String::from).collect(),
            indexes: vec![],
            foreign_keys: vec![],
            incoming_foreign_keys: vec![],
            structure_version: String::new(),
        }
    }

    #[test]
    fn deterministic_order_by_prefers_primary_keys_then_non_lob_columns() {
        let reg = DialectRegistry::default();
        let pg = reg.dialect_for(DbType::PostgreSql, "");

        let with_pk = sample_detail(
            vec![("id", "INTEGER", true), ("name", "TEXT", false), ("raw", "BLOB", false)],
            vec!["id"],
        );
        assert_eq!(
            build_transfer_order_by_cols(pg.as_ref(), Some(&with_pk)),
            vec!["\"id\""]
        );

        let no_pk = sample_detail(
            vec![("code", "TEXT", false), ("payload", "BLOB", false), ("qty", "INT", false)],
            vec![],
        );
        assert_eq!(
            build_transfer_order_by_cols(pg.as_ref(), Some(&no_pk)),
            vec!["\"code\"", "\"qty\""]
        );
    }

    #[test]
    fn match_columns_rejects_sqlite_blob_even_when_result_column_type_name_is_none() {
        // P2-13: SQLite queries return `ResultColumn.type_name = None`; declared `src_detail` must still block BLOB.
        let src_cols = vec![
            ResultColumn {
                key: "id".into(),
                label: "id".into(),
                type_name: None,
                nullable: false,
                source_table: None,
                source_column: None,
                editable: false,
                remarks: None,
            },
            ResultColumn {
                key: "payload".into(),
                label: "payload".into(),
                type_name: None,
                nullable: true,
                source_table: None,
                source_column: None,
                editable: false,
                remarks: None,
            },
        ];
        let src_detail = sample_detail(
            vec![("id", "INTEGER", true), ("payload", "BLOB", false)],
            vec!["id"],
        );
        let dst_detail = sample_detail(
            vec![("id", "INTEGER", true), ("payload", "TEXT", false)],
            vec!["id"],
        );
        let err = DataTransferService::match_columns(&src_cols, Some(&src_detail), &dst_detail)
            .expect_err("SQLite BLOB source column must be rejected via src_detail");
        assert_eq!(err.status, 400);
    }
}
