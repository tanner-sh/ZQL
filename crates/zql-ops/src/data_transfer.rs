use crate::coordinator::{BackgroundTaskCoordinator, OperationKind};
use crate::diff::is_binary_or_lob;
use crate::i18n::diff_transfer as i18n;
use crate::i18n::diff_transfer::DiffTransferMsg;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{BufWriter, Write};
use std::sync::Arc;
use std::time::Instant;
use uuid::Uuid;
use zql_core::{
    CellValue, ConnectionProfile, DbType, ErrorCode, ExecutionGuard, ImportConflictMode,
    StatementKind, ZqlError, ZqlResult,
};
use zql_dialects::{DialectRegistry, SqlClassifier};
use zql_engine::{EngineHub, QueryBatch};
use zql_store::{NewAuditEvent, SqlFileExecutionRecord, Store};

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
    #[serde(default)]
    pub rows_read: usize,
    #[serde(default)]
    pub rows_skipped: usize,
    #[serde(default)]
    pub count_exact: bool,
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
    /// Canonical target metadata column names (preserving target case/spelling for quoting).
    matched_columns: Vec<String>,
    skipped_source_columns: Vec<String>,
}

#[derive(Debug, Default)]
struct TransferRowCounts {
    rows_read: usize,
    rows_written: usize,
    rows_skipped: usize,
    count_exact: bool,
    initialized: bool,
}

impl TransferRowCounts {
    fn record_batch(
        &mut self,
        dst_db_type: DbType,
        conflict_mode: ImportConflictMode,
        conflict: &zql_dialects::ImportConflictStyle,
        chunk_len: usize,
        affected: i64,
    ) {
        self.rows_read += chunk_len;
        let is_mysql_on_duplicate_update = dst_db_type.is_mysql_compatible()
            && conflict_mode == ImportConflictMode::Upsert
            && !conflict.conflict_clause.is_empty();
        let driver_exact =
            dst_db_type != DbType::ClickHouse && !is_mysql_on_duplicate_update && affected >= 0;
        if !self.initialized {
            self.count_exact = driver_exact;
            self.initialized = true;
        } else {
            self.count_exact &= driver_exact;
        }
        if driver_exact {
            let written = (affected as usize).min(chunk_len);
            self.rows_written += written;
            self.rows_skipped += chunk_len.saturating_sub(written);
        } else {
            // Driver does not expose unambiguous per-row write counts (e.g. ClickHouse returns 0;
            // MySQL ON DUPLICATE KEY UPDATE counts each updated row as 2).
            self.rows_written += chunk_len;
        }
    }

    fn effective_exact(&self, dst_db_type: DbType, conflict_mode: ImportConflictMode) -> bool {
        if self.initialized {
            self.count_exact
        } else {
            dst_db_type != DbType::ClickHouse
                && !(dst_db_type.is_mysql_compatible()
                    && conflict_mode == ImportConflictMode::Upsert)
        }
    }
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

    fn ensure_profiles_current(
        &self,
        src_profile: &ConnectionProfile,
        dst_profile: &ConnectionProfile,
    ) -> ZqlResult<()> {
        self.engine.pools.ensure_current(src_profile)?;
        if dst_profile.id != src_profile.id {
            self.engine.pools.ensure_current(dst_profile)?;
        }
        Ok(())
    }

    /// Returns `(read_sql, is_user_sql)`.
    fn resolve_read_sql(
        req: &DataTransferRequest,
        src_db_type: zql_core::DbType,
        src_dialect: &dyn zql_dialects::DatabaseDialect,
        src_detail: Option<&zql_core::ObjectDetail>,
    ) -> ZqlResult<(String, bool)> {
        if let Some(sql) = req
            .source_sql
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let trimmed = sql.trim_end_matches(';').trim();
            if !SqlClassifier::is_readonly_query(trimmed, src_db_type) {
                return Err(ZqlError::forbidden(
                    ErrorCode::ReadonlyQueryRequired,
                    DiffTransferMsg::TransferSourceReadonlyRequired.text(),
                ));
            }
            Ok((trimmed.to_string(), true))
        } else if let Some(tbl) = req
            .source_table
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let q = src_dialect.qualified_name(req.source_schema.as_deref(), tbl);
            let order_cols = build_transfer_order_by_cols(src_dialect, src_detail);
            let sql = if order_cols.is_empty() {
                format!("SELECT * FROM {q}")
            } else {
                format!("SELECT * FROM {q} ORDER BY {}", order_cols.join(", "))
            };
            Ok((sql, false))
        } else {
            Err(ZqlError::bad_request(
                DiffTransferMsg::TransferSourceMissing.text(),
            ))
        }
    }

    /// Wrap arbitrary user `source_sql` in a derived-table subquery before outer pagination so
    /// existing `LIMIT` / `OFFSET` / `ORDER BY` clauses inside `source_sql` are preserved cleanly.
    fn build_paged_read_sql(
        read_sql: &str,
        is_user_sql: bool,
        src_dialect: &dyn zql_dialects::DatabaseDialect,
    ) -> String {
        if !is_user_sql {
            return read_sql.to_string();
        }
        let trimmed = read_sql.trim().trim_end_matches(';').trim_end();
        // SQL Server forbids CTE (`WITH ...`) inside derived tables and handles pagination natively.
        if src_dialect.db_type() == DbType::SqlServer
            && !src_dialect.supports_cte_result_pushdown()
            && trimmed
                .get(..4)
                .is_some_and(|p| p.eq_ignore_ascii_case("WITH"))
        {
            return trimmed.to_string();
        }
        let inner = src_dialect.result_pushdown_source(trimmed);
        format!("SELECT * FROM (\n{inner}\n) zql_transfer_src")
    }

    fn match_columns(
        raw_columns: &[zql_core::ResultColumn],
        src_detail: Option<&zql_core::ObjectDetail>,
        dst_detail: &zql_core::ObjectDetail,
    ) -> ZqlResult<ColumnMatch> {
        let src_exact_types: HashMap<&str, &str> = src_detail
            .map(|d| {
                d.columns
                    .iter()
                    .map(|c| (c.name.as_str(), c.type_name.as_str()))
                    .collect()
            })
            .unwrap_or_default();
        let src_folded_types: HashMap<String, &str> = src_detail
            .map(|d| {
                d.columns
                    .iter()
                    .map(|c| (c.name.to_lowercase(), c.type_name.as_str()))
                    .collect()
            })
            .unwrap_or_default();

        let mut exact_dst: HashMap<&str, usize> = HashMap::with_capacity(dst_detail.columns.len());
        let mut folded_dst: HashMap<String, Vec<usize>> =
            HashMap::with_capacity(dst_detail.columns.len());
        for (idx, col) in dst_detail.columns.iter().enumerate() {
            if zql_engine::data_edit::is_generated_column(col) {
                continue;
            }
            exact_dst.entry(col.name.as_str()).or_insert(idx);
            folded_dst
                .entry(col.name.to_lowercase())
                .or_default()
                .push(idx);
        }

        let mut matched_indices = Vec::new();
        let mut matched_columns = Vec::new();
        let mut skipped_source_columns = Vec::new();
        let mut used_dst_indices: HashMap<usize, String> = HashMap::new();

        for (i, col) in raw_columns.iter().enumerate() {
            let lower = col.label.to_lowercase();
            let src_type = col
                .type_name
                .as_deref()
                .filter(|t| !t.trim().is_empty())
                .or_else(|| src_exact_types.get(col.label.as_str()).copied())
                .or_else(|| src_folded_types.get(&lower).copied());
            if src_type.is_some_and(is_binary_or_lob) {
                return Err(ZqlError::bad_request(
                    i18n::format_transfer_binary_col_unsupported(&col.label),
                ));
            }

            let resolved_dst_idx = if let Some(&idx) = exact_dst.get(col.label.as_str()) {
                Some(idx)
            } else if let Some(candidates) = folded_dst.get(&lower) {
                if candidates.len() == 1 {
                    Some(candidates[0])
                } else {
                    let names: Vec<String> = candidates
                        .iter()
                        .map(|&idx| dst_detail.columns[idx].name.clone())
                        .collect();
                    return Err(ZqlError::bad_request(
                        i18n::format_transfer_ambiguous_target_column(&col.label, &names),
                    ));
                }
            } else {
                None
            };

            let Some(dst_idx) = resolved_dst_idx else {
                skipped_source_columns.push(col.label.clone());
                continue;
            };

            let dst_col = &dst_detail.columns[dst_idx];
            if is_binary_or_lob(&dst_col.type_name) {
                return Err(ZqlError::bad_request(
                    i18n::format_transfer_binary_col_unsupported(&dst_col.name),
                ));
            }
            if let Some(first_src) = used_dst_indices.get(&dst_idx) {
                return Err(ZqlError::bad_request(
                    i18n::format_transfer_duplicate_target_column(
                        &dst_col.name,
                        first_src,
                        &col.label,
                    ),
                ));
            }
            used_dst_indices.insert(dst_idx, col.label.clone());
            matched_indices.push(i);
            matched_columns.push(dst_col.name.clone());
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

        ExecutionGuard::check_production(
            &src_profile,
            req.source_production_confirmation.as_deref(),
        )?;
        ExecutionGuard::check_execution(
            &dst_profile,
            StatementKind::Mutation,
            req.target_production_confirmation.as_deref(),
            &[],
            true,
        )?;

        // Register BOTH endpoints in coordinator BEFORE any async metadata/pool wait (#01).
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

        let src_dialect = self
            .dialects
            .dialect_for(src_profile.db_type, &src_profile.jdbc_url);
        let dst_dialect = self
            .dialects
            .dialect_for(dst_profile.db_type, &dst_profile.jdbc_url);
        let src_detail = if req
            .source_sql
            .as_deref()
            .map(str::trim)
            .is_none_or(str::is_empty)
            && let Some(tbl) = req
                .source_table
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            self.engine
                .metadata
                .object_detail(src_profile.id, req.source_schema.as_deref(), tbl)
                .await
                .ok()
        } else {
            None
        };
        let (read_sql, is_user_sql) = Self::resolve_read_sql(
            req,
            src_profile.db_type,
            src_dialect.as_ref(),
            src_detail.as_ref(),
        )?;
        let dst_detail = self
            .engine
            .metadata
            .object_detail(
                dst_profile.id,
                req.target_schema.as_deref(),
                &req.target_table,
            )
            .await?;
        self.ensure_profiles_current(&src_profile, &dst_profile)?;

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
                        ZqlError::internal(i18n::format_transfer_write_script_failed(
                            "writer closed",
                        ))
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
                self.ensure_profiles_current(&src_profile, &dst_profile)?;

                let (rows_staged, stmt_count, col_match) = if src_pooled
                    .session()
                    .supports_streaming_batches()
                {
                    let read_cancel = cancel.child_token();
                    let (batch_tx, batch_rx) = tokio::sync::mpsc::channel::<QueryBatch>(4);
                    let producer = src_pooled.session().query_batches(
                        &read_sql,
                        &[],
                        0,
                        TRANSFER_STREAM_PAGE_SIZE,
                        1800,
                        read_cancel.clone(),
                        batch_tx,
                    );
                    let consumer = async {
                        // Own `batch_rx` inside consumer so ANY early error immediately drops the
                        // channel and unblocks the producer rather than deadlocking `tokio::join!` (#16).
                        let mut rx = batch_rx;
                        let res: ZqlResult<(usize, i64, Option<ColumnMatch>)> = async {
                            let mut rows_staged = 0usize;
                            let mut stmt_count = 0i64;
                            let mut col_match: Option<ColumnMatch> = None;
                            let mut col_list = String::new();
                            let mut conflict: Option<zql_dialects::ImportConflictStyle> = None;

                            while let Some(batch) = rx.recv().await {
                                if cancel.is_cancelled() {
                                    return Err(ZqlError::new(
                                        409,
                                        ErrorCode::SqlCancelled,
                                        DiffTransferMsg::TransferPrepareCancelled.text(),
                                    ));
                                }
                                self.ensure_profiles_current(&src_profile, &dst_profile)?;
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
                                            std::mem::replace(
                                                &mut out_buf,
                                                String::with_capacity(64 * 1024),
                                            ),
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
                            Ok((rows_staged, stmt_count, col_match))
                        }
                        .await;
                        drop(rx);
                        if res.is_err() {
                            read_cancel.cancel();
                        }
                        res
                    };

                    let (prod_res, cons_res) = tokio::join!(producer, consumer);
                    let (rows_staged, stmt_count, mut col_match) = cons_res?;
                    let summary = prod_res?;
                    if col_match.is_none() && !summary.columns.is_empty() {
                        let matched = Self::match_columns(
                            &summary.columns,
                            src_detail.as_ref(),
                            &dst_detail,
                        )?;
                        let _ = dst_dialect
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
                        col_match = Some(matched);
                    }
                    (rows_staged, stmt_count, col_match)
                } else {
                    // Non-streaming driver (ClickHouse / external Agent): bounded paged reads (#30).
                    let paged_base =
                        Self::build_paged_read_sql(&read_sql, is_user_sql, src_dialect.as_ref());
                    let mut rows_staged = 0usize;
                    let mut stmt_count = 0i64;
                    let mut col_match: Option<ColumnMatch> = None;
                    let mut expected_col_count: Option<usize> = None;
                    let mut col_list = String::new();
                    let mut conflict: Option<zql_dialects::ImportConflictStyle> = None;

                    // Inspect original unwrapped column labels before subquery wrapping on drivers
                    // with zero-row prepare (`describe_query_columns`), preventing SQLite's derived-table
                    // column renaming (`id` -> `id:1`) from hiding duplicate source aliases (#08).
                    if is_user_sql
                        && matches!(src_profile.db_type, DbType::Sqlite | DbType::PostgreSql)
                    {
                        let raw_cols = src_pooled
                            .session()
                            .describe_query_columns(&read_sql, 300, cancel.clone())
                            .await?;
                        if !raw_cols.is_empty() {
                            let matched =
                                Self::match_columns(&raw_cols, src_detail.as_ref(), &dst_detail)?;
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
                            expected_col_count = Some(raw_cols.len());
                        }
                    }

                    let mut offset = 0usize;

                    loop {
                        if cancel.is_cancelled() {
                            return Err(ZqlError::new(
                                409,
                                ErrorCode::SqlCancelled,
                                DiffTransferMsg::TransferPrepareCancelled.text(),
                            ));
                        }
                        self.ensure_profiles_current(&src_profile, &dst_profile)?;
                        let page_sql =
                            src_dialect.page_query(&paged_base, TRANSFER_STREAM_PAGE_SIZE, offset);
                        let mut qr = src_pooled
                            .session()
                            .execute_query(
                                &page_sql,
                                &[],
                                TRANSFER_STREAM_PAGE_SIZE,
                                300,
                                cancel.clone(),
                            )
                            .await?;
                        crate::strip_pagination_helper_column(&mut qr, src_dialect.as_ref());
                        if let Some(expected) = expected_col_count
                            && !qr.columns.is_empty()
                            && qr.columns.len() != expected
                        {
                            return Err(ZqlError::bad_request(
                                i18n::format_transfer_column_count_mismatch(
                                    expected,
                                    qr.columns.len(),
                                ),
                            ));
                        }
                        if col_match.is_none() && !qr.columns.is_empty() {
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
                        let mut out_buf = String::with_capacity(64 * 1024);
                        for chunk in Self::effective_batch_chunks(
                            dst_dialect.as_ref(),
                            conflict_ref,
                            &matched_ref.matched_indices,
                            &page_rows,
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
                                    std::mem::replace(
                                        &mut out_buf,
                                        String::with_capacity(64 * 1024),
                                    ),
                                )
                                .await?;
                            }
                        }
                        if !out_buf.is_empty() {
                            send_chunk(&chunk_tx, out_buf).await?;
                        }
                        rows_staged += page_len;
                        op_guard
                            .update_progress(Some("STAGING"), rows_staged as u64, None)
                            .await;
                        if page_len < TRANSFER_STREAM_PAGE_SIZE {
                            break;
                        }
                        offset += page_len;
                    }
                    (rows_staged, stmt_count, col_match)
                };

                self.ensure_profiles_current(&src_profile, &dst_profile)?;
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
        let execution = self
            .store
            .create_sql_file_execution(&SqlFileExecutionRecord {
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
        ExecutionGuard::check_production(
            &src_profile,
            req.source_production_confirmation.as_deref(),
        )?;
        ExecutionGuard::check_execution(
            &dst_profile,
            StatementKind::Mutation,
            req.target_production_confirmation.as_deref(),
            &[],
            true,
        )?;

        // Register BOTH endpoints in coordinator BEFORE any async metadata/pool wait (#01).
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

        let src_dialect = self
            .dialects
            .dialect_for(src_profile.db_type, &src_profile.jdbc_url);
        let dst_dialect = self
            .dialects
            .dialect_for(dst_profile.db_type, &dst_profile.jdbc_url);
        let src_detail = if req
            .source_sql
            .as_deref()
            .map(str::trim)
            .is_none_or(str::is_empty)
            && let Some(tbl) = req
                .source_table
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            self.engine
                .metadata
                .object_detail(src_profile.id, req.source_schema.as_deref(), tbl)
                .await
                .ok()
        } else {
            None
        };
        let (read_sql, is_user_sql) = Self::resolve_read_sql(
            req,
            src_profile.db_type,
            src_dialect.as_ref(),
            src_detail.as_ref(),
        )?;

        let dst_detail = self
            .engine
            .metadata
            .object_detail(
                dst_profile.id,
                req.target_schema.as_deref(),
                &req.target_table,
            )
            .await?;
        self.ensure_profiles_current(&src_profile, &dst_profile)?;

        let dst_qualified =
            dst_dialect.qualified_name(req.target_schema.as_deref(), &dst_detail.name);

        let same_sqlite_db = src_profile.db_type == DbType::Sqlite
            && dst_profile.db_type == DbType::Sqlite
            && (src_profile.id == dst_profile.id || src_profile.jdbc_url == dst_profile.jdbc_url);

        let (dst_session, _tunnel) = self.engine.pools.open_dedicated(dst_profile.id).await?;
        // Re-verify initial confirmed snapshots AFTER opening the target session and BEFORE any write (#01).
        self.ensure_profiles_current(&src_profile, &dst_profile)?;
        let use_tx = dst_dialect.supports_transactions();
        if use_tx {
            dst_session.begin_transaction().await?;
        }

        let mut counts = TransferRowCounts::default();
        let mut col_match: Option<ColumnMatch> = None;

        let transfer_res: ZqlResult<()> = async {
            let mut col_list = String::new();
            let mut conflict: Option<zql_dialects::ImportConflictStyle> = None;

            let use_streaming = if same_sqlite_db {
                false
            } else {
                let probe = self.engine.pools.borrow(src_profile.id).await?;
                self.ensure_profiles_current(&src_profile, &dst_profile)?;
                probe.session().supports_streaming_batches()
            };

            if !use_streaming {
                // Same SQLite file (release source session before writing) OR non-streaming driver
                // (ClickHouse / external Agent): bounded paged reads over wrapped user SQL (#19, #30).
                let paged_base =
                    Self::build_paged_read_sql(&read_sql, is_user_sql, src_dialect.as_ref());
                let held_src = if same_sqlite_db {
                    None
                } else {
                    let s = self.engine.pools.borrow(src_profile.id).await?;
                    self.ensure_profiles_current(&src_profile, &dst_profile)?;
                    Some(s)
                };
                let mut expected_col_count: Option<usize> = None;

                // Inspect original unwrapped column labels via zero-row prepare before subquery
                // wrapping so SQLite's derived-table disambiguation (`id` -> `id:1`) never hides
                // duplicate source aliases (#08) and legitimate colon names (`"a:1"`) are preserved.
                if is_user_sql && matches!(src_profile.db_type, DbType::Sqlite | DbType::PostgreSql)
                {
                    let raw_cols = if let Some(src_pooled) = held_src.as_ref() {
                        src_pooled
                            .session()
                            .describe_query_columns(&read_sql, 300, cancel.clone())
                            .await?
                    } else {
                        let src_pooled = self.engine.pools.borrow(src_profile.id).await?;
                        self.ensure_profiles_current(&src_profile, &dst_profile)?;
                        src_pooled
                            .session()
                            .describe_query_columns(&read_sql, 300, cancel.clone())
                            .await?
                    };
                    if !raw_cols.is_empty() {
                        let matched =
                            Self::match_columns(&raw_cols, src_detail.as_ref(), &dst_detail)?;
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
                        expected_col_count = Some(raw_cols.len());
                    }
                }

                let mut offset = 0usize;
                loop {
                    if cancel.is_cancelled() {
                        return Err(ZqlError::new(
                            409,
                            ErrorCode::SqlCancelled,
                            DiffTransferMsg::TransferCancelled.text(),
                        ));
                    }
                    self.ensure_profiles_current(&src_profile, &dst_profile)?;
                    let page_sql =
                        src_dialect.page_query(&paged_base, TRANSFER_STREAM_PAGE_SIZE, offset);
                    let mut qr = if let Some(src_pooled) = held_src.as_ref() {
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
                    } else {
                        let src_pooled = self.engine.pools.borrow(src_profile.id).await?;
                        self.ensure_profiles_current(&src_profile, &dst_profile)?;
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
                    if let Some(expected) = expected_col_count
                        && !qr.columns.is_empty()
                        && qr.columns.len() != expected
                    {
                        return Err(ZqlError::bad_request(
                            i18n::format_transfer_column_count_mismatch(expected, qr.columns.len()),
                        ));
                    }
                    if col_match.is_none() && !qr.columns.is_empty() {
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
                        self.ensure_profiles_current(&src_profile, &dst_profile)?;
                        let stmt = Self::format_insert_batch(
                            dst_dialect.as_ref(),
                            conflict_ref,
                            &dst_qualified,
                            &col_list,
                            &matched_ref.matched_indices,
                            chunk,
                        );
                        let affected = dst_session
                            .execute_update(&stmt, &[], 300, cancel.clone())
                            .await?;
                        counts.record_batch(
                            dst_profile.db_type,
                            req.conflict_mode,
                            conflict_ref,
                            chunk.len(),
                            affected,
                        );
                        op_guard
                            .update_progress(Some("WRITING"), counts.rows_written as u64, None)
                            .await;
                    }
                    if page_len < TRANSFER_STREAM_PAGE_SIZE {
                        break;
                    }
                    offset += page_len;
                }
            } else {
                let src_pooled = self.engine.pools.borrow(src_profile.id).await?;
                self.ensure_profiles_current(&src_profile, &dst_profile)?;
                let read_cancel = cancel.child_token();
                let (batch_tx, batch_rx) = tokio::sync::mpsc::channel::<QueryBatch>(4);
                let producer = src_pooled.session().query_batches(
                    &read_sql,
                    &[],
                    0,
                    TRANSFER_STREAM_PAGE_SIZE,
                    1800,
                    read_cancel.clone(),
                    batch_tx,
                );
                let consumer = async {
                    let mut rx = batch_rx;
                    let res: ZqlResult<()> = async {
                        while let Some(batch) = rx.recv().await {
                            if cancel.is_cancelled() {
                                return Err(ZqlError::new(
                                    409,
                                    ErrorCode::SqlCancelled,
                                    DiffTransferMsg::TransferCancelled.text(),
                                ));
                            }
                            self.ensure_profiles_current(&src_profile, &dst_profile)?;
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
                            for chunk in Self::effective_batch_chunks(
                                dst_dialect.as_ref(),
                                conflict_ref,
                                &matched_ref.matched_indices,
                                &batch.rows,
                            ) {
                                if cancel.is_cancelled() {
                                    return Err(ZqlError::new(
                                        409,
                                        ErrorCode::SqlCancelled,
                                        DiffTransferMsg::TransferCancelled.text(),
                                    ));
                                }
                                self.ensure_profiles_current(&src_profile, &dst_profile)?;
                                let stmt = Self::format_insert_batch(
                                    dst_dialect.as_ref(),
                                    conflict_ref,
                                    &dst_qualified,
                                    &col_list,
                                    &matched_ref.matched_indices,
                                    chunk,
                                );
                                let affected = dst_session
                                    .execute_update(&stmt, &[], 300, cancel.clone())
                                    .await?;
                                counts.record_batch(
                                    dst_profile.db_type,
                                    req.conflict_mode,
                                    conflict_ref,
                                    chunk.len(),
                                    affected,
                                );
                                op_guard
                                    .update_progress(
                                        Some("WRITING"),
                                        counts.rows_written as u64,
                                        None,
                                    )
                                    .await;
                            }
                        }
                        Ok(())
                    }
                    .await;
                    drop(rx);
                    if res.is_err() {
                        read_cancel.cancel();
                    }
                    res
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
                self.ensure_profiles_current(&src_profile, &dst_profile)?;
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

        let count_exact = counts.effective_exact(dst_profile.db_type, req.conflict_mode);
        let done = counts.rows_written;
        let rows_read = counts.rows_read;
        let rows_skipped = counts.rows_skipped;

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
            detail: Some(format!(
                "rows={done}, rowsRead={rows_read}, rowsSkipped={rows_skipped}, exact={count_exact}, targetTable={}",
                req.target_table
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
                "fromConnection={}, rows={done}, rowsRead={rows_read}, rowsSkipped={rows_skipped}, exact={count_exact}",
                src_profile.id
            )),
            ..Default::default()
        });

        let matched = col_match.unwrap_or(ColumnMatch {
            matched_indices: Vec::new(),
            matched_columns: Vec::new(),
            skipped_source_columns: Vec::new(),
        });

        Ok(DataTransferResult {
            rows_transferred: done,
            rows_read,
            rows_skipped,
            count_exact,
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
                    generated_expression: None,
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
            vec![
                ("id", "INTEGER", true),
                ("name", "TEXT", false),
                ("raw", "BLOB", false),
            ],
            vec!["id"],
        );
        assert_eq!(
            build_transfer_order_by_cols(pg.as_ref(), Some(&with_pk)),
            vec!["\"id\""]
        );

        let no_pk = sample_detail(
            vec![
                ("code", "TEXT", false),
                ("payload", "BLOB", false),
                ("qty", "INT", false),
            ],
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

    #[test]
    fn match_columns_prefers_exact_then_unique_fold_and_rejects_ambiguous_or_duplicate() {
        let make_col = |name: &str| ResultColumn {
            key: name.into(),
            label: name.into(),
            type_name: None,
            nullable: true,
            source_table: None,
            source_column: None,
            editable: false,
            remarks: None,
        };

        // Case 1: H2/Oracle-style uppercase target matched from lowercase source -> keeps target spelling
        let dst_upper = sample_detail(
            vec![("ID", "INTEGER", true), ("NAME", "VARCHAR", false)],
            vec!["ID"],
        );
        let matched = DataTransferService::match_columns(
            &[make_col("id"), make_col("name"), make_col("extra")],
            None,
            &dst_upper,
        )
        .unwrap();
        assert_eq!(matched.matched_indices, vec![0, 1]);
        assert_eq!(matched.matched_columns, vec!["ID", "NAME"]);
        assert_eq!(matched.skipped_source_columns, vec!["extra"]);

        // Case 2: Duplicate source columns mapping to same target (exact or folded) -> rejected
        assert!(
            DataTransferService::match_columns(
                &[make_col("id"), make_col("ID")],
                None,
                &dst_upper,
            )
            .is_err()
        );

        // Case 3: Target has both "id" and "ID": exact matches succeed, ambiguous "Id" fails
        let dst_mixed = sample_detail(
            vec![("id", "INTEGER", true), ("ID", "INTEGER", false)],
            vec!["id"],
        );
        let exact_both =
            DataTransferService::match_columns(&[make_col("id"), make_col("ID")], None, &dst_mixed)
                .unwrap();
        assert_eq!(exact_both.matched_columns, vec!["id", "ID"]);
        assert!(DataTransferService::match_columns(&[make_col("Id")], None, &dst_mixed).is_err());

        // Case 4: Target generated columns are excluded from INSERT matching and marked skipped
        let mut dst_gen = sample_detail(
            vec![
                ("id", "INTEGER", true),
                ("val", "INTEGER", false),
                ("doubled", "INTEGER", false),
                ("tripled", "INTEGER", false),
            ],
            vec!["id"],
        );
        dst_gen.columns[2].extra = Some("VIRTUAL GENERATED".into());
        dst_gen.columns[3].extra = Some("STORED GENERATED".into());
        let matched_gen = DataTransferService::match_columns(
            &[
                make_col("id"),
                make_col("val"),
                make_col("doubled"),
                make_col("tripled"),
            ],
            None,
            &dst_gen,
        )
        .unwrap();
        assert_eq!(matched_gen.matched_indices, vec![0, 1]);
        assert_eq!(matched_gen.matched_columns, vec!["id", "val"]);
        assert_eq!(
            matched_gen.skipped_source_columns,
            vec!["doubled", "tripled"]
        );
    }

    #[test]
    fn transfer_row_counts_handles_skip_clickhouse_and_mysql_upsert_semantics() {
        let plain = zql_dialects::ImportConflictStyle::plain();
        let skip = zql_dialects::ImportConflictStyle::new("INSERT OR IGNORE INTO", "");
        let mysql_upsert = zql_dialects::ImportConflictStyle::new(
            "INSERT INTO",
            "ON DUPLICATE KEY UPDATE `name` = VALUES(`name`)",
        );

        // SQLite SKIP: 2 read, 1 affected -> 1 written, 1 skipped, exact=true
        let mut c_skip = TransferRowCounts::default();
        c_skip.record_batch(DbType::Sqlite, ImportConflictMode::Skip, &skip, 2, 1);
        assert_eq!(c_skip.rows_read, 2);
        assert_eq!(c_skip.rows_written, 1);
        assert_eq!(c_skip.rows_skipped, 1);
        assert!(c_skip.effective_exact(DbType::Sqlite, ImportConflictMode::Skip));

        // ClickHouse INSERT: execute_update returns 0 -> falls back to submitted chunk len, exact=false
        let mut c_ch = TransferRowCounts::default();
        c_ch.record_batch(DbType::ClickHouse, ImportConflictMode::Insert, &plain, 5, 0);
        assert_eq!(c_ch.rows_read, 5);
        assert_eq!(c_ch.rows_written, 5);
        assert_eq!(c_ch.rows_skipped, 0);
        assert!(!c_ch.effective_exact(DbType::ClickHouse, ImportConflictMode::Insert));

        // MySQL ON DUPLICATE KEY UPDATE: affected=4 for 2 updated rows must NOT inflate written count to 4
        let mut c_my = TransferRowCounts::default();
        c_my.record_batch(
            DbType::MySql,
            ImportConflictMode::Upsert,
            &mysql_upsert,
            2,
            4,
        );
        assert_eq!(c_my.rows_read, 2);
        assert_eq!(c_my.rows_written, 2);
        assert_eq!(c_my.rows_skipped, 0);
        assert!(!c_my.effective_exact(DbType::MySql, ImportConflictMode::Upsert));
    }
}
