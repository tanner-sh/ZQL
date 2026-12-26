use crate::i18n::ops::{
    OpsMsg, format_csv_header_parse_failed, format_csv_row_column_mismatch,
    format_csv_row_parse_failed, format_import_conflict_unsupported,
    format_import_duplicate_header, format_import_empty_header, format_import_integer_out_of_range,
    format_import_row_column_mismatch, format_import_unknown_columns,
    format_json_element_not_object, format_json_import_parse_failed,
    format_json_record_field_mismatch, format_xlsx_row_column_mismatch,
};
use crate::metadata::MetadataCacheService;
use crate::pool::PoolRegistry;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;
use zql_core::xlsx::read_xlsx;
use zql_core::{
    CellValue, ColumnInfo, DbType, ExecutionGuard, ImportConflictMode, StatementKind, ZqlError,
    ZqlResult,
};
use zql_dialects::{
    DatabaseDialect, DetailedStatementKind, DialectRegistry, SqlClassifier, SqlSplitter,
};
use zql_store::{NewAuditEvent, Store};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ImportFormat {
    Csv,
    Json,
    Xlsx,
    Sql,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ImportRequest {
    pub connection_id: i64,
    pub schema_name: Option<String>,
    pub table_name: String,
    pub format: ImportFormat,
    #[serde(default)]
    pub conflict_mode: ImportConflictMode,
    pub payload: Vec<u8>,
    pub production_confirmation: Option<String>,
    pub actor: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ImportResult {
    pub statements_executed: usize,
    pub rows_imported: usize,
    #[serde(default)]
    pub rows_read: usize,
    #[serde(default)]
    pub rows_skipped: usize,
    pub generated_script_preview: Vec<String>,
}

pub struct DataImportService {
    store: Arc<Store>,
    pools: Arc<PoolRegistry>,
    dialects: Arc<DialectRegistry>,
    metadata: Arc<MetadataCacheService>,
}

impl DataImportService {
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

    /// Generate dialect-aware import SQL statements from CSV/JSON/XLSX/SQL bytes.
    pub async fn generate_import_statements(
        &self,
        req: &ImportRequest,
    ) -> ZqlResult<(Vec<String>, usize)> {
        let profile = self.store.get_connection(req.connection_id)?;
        let dialect = self
            .dialects
            .dialect_for(profile.db_type, &profile.jdbc_url);

        if req.format == ImportFormat::Sql {
            let payload = req.payload.clone();
            let db_type = profile.db_type;
            let locale = zql_core::i18n::current_locale();
            let stmts = tokio::task::spawn_blocking(move || -> ZqlResult<Vec<String>> {
                zql_core::i18n::with_locale(locale, || {
                    let text = String::from_utf8(payload)
                        .map_err(|_| ZqlError::bad_request(OpsMsg::SqlImportNotUtf8.text()))?;
                    let spans = SqlSplitter::split(&text, db_type, None);
                    Ok(spans.into_iter().map(|s| s.sql).collect())
                })
            })
            .await
            .map_err(|e| ZqlError::internal(format!("Import SQL split task failed: {e}")))??;
            let count = stmts.len();
            return Ok((stmts, count));
        }

        let payload = req.payload.clone();
        let format = req.format;
        let locale = zql_core::i18n::current_locale();
        let (headers, rows) = tokio::task::spawn_blocking(
            move || -> ZqlResult<(Vec<String>, Vec<Vec<CellValue>>)> {
                zql_core::i18n::with_locale(locale, || match format {
                    ImportFormat::Csv => parse_csv_rows(&payload),
                    ImportFormat::Json => parse_json_rows(&payload),
                    ImportFormat::Xlsx => {
                        let tbl = read_xlsx(&payload)?;
                        let headers: Vec<String> = tbl
                            .headers
                            .into_iter()
                            .map(|h| h.trim().to_string())
                            .collect();
                        let mut rows: Vec<Vec<CellValue>> = Vec::with_capacity(tbl.rows.len());
                        for (row_idx, r) in tbl.rows.into_iter().enumerate() {
                            if r.len() != headers.len() {
                                return Err(ZqlError::bad_request(
                                    format_xlsx_row_column_mismatch(
                                        row_idx + 1,
                                        r.len(),
                                        headers.len(),
                                    ),
                                ));
                            }
                            rows.push(
                                r.into_iter()
                                    .map(|opt| opt.map(CellValue::from).unwrap_or(CellValue::Null))
                                    .collect(),
                            );
                        }
                        Ok((headers, rows))
                    }
                    ImportFormat::Sql => unreachable!(),
                })
            },
        )
        .await
        .map_err(|e| ZqlError::internal(format!("Import parse task failed: {e}")))??;

        if headers.is_empty() || rows.is_empty() {
            return Ok((vec![], 0));
        }

        let detail = self
            .metadata
            .object_detail(profile.id, req.schema_name.as_deref(), &req.table_name)
            .await?;
        validate_import_headers_and_rows(&headers, &rows, &detail.columns, profile.db_type)?;

        let conflict = dialect
            .import_conflict_style(req.conflict_mode, &headers, &detail.primary_keys)
            .ok_or_else(|| {
                ZqlError::bad_request(format_import_conflict_unsupported(
                    profile.db_type,
                    req.conflict_mode,
                ))
            })?;

        let qualified = dialect.qualified_name(req.schema_name.as_deref(), &req.table_name);
        let col_list = headers
            .iter()
            .map(|h| dialect.quote_identifier(h))
            .collect::<Vec<_>>()
            .join(", ");

        let batch_size = if dialect.supports_multi_row_values() {
            100
        } else {
            1
        };
        let total_rows = rows.len();
        let mut statements = Vec::new();

        for chunk in rows.chunks(batch_size) {
            let tuples: Vec<String> = chunk
                .iter()
                .map(|r| {
                    let vals = (0..headers.len())
                        .map(|i| dialect.script_literal(r.get(i).unwrap_or(&CellValue::Null)))
                        .collect::<Vec<_>>()
                        .join(", ");
                    format!("({vals})")
                })
                .collect();
            let suffix = if conflict.conflict_clause.is_empty() {
                String::new()
            } else {
                format!(" {}", conflict.conflict_clause)
            };
            statements.push(format!(
                "{} {qualified} ({col_list}) {} {}{suffix}",
                conflict.insert_keyword,
                conflict.values_keyword,
                tuples.join(", ")
            ));
        }

        Ok((statements, total_rows))
    }

    /// Generate a complete batch import SQL script joined with the target dialect's
    /// `script_statement_separator()` (e.g. `\nGO\n` for SQL Server, `;\n` for others).
    pub async fn generate_import_script(&self, req: &ImportRequest) -> ZqlResult<(String, usize)> {
        let profile = self.store.get_connection(req.connection_id)?;
        let dialect = self
            .dialects
            .dialect_for(profile.db_type, &profile.jdbc_url);
        let (statements, total_rows) = self.generate_import_statements(req).await?;
        Ok((
            join_import_script(dialect.as_ref(), &statements),
            total_rows,
        ))
    }

    /// Execute CSV/JSON/XLSX/SQL import inside a transaction with ExecutionGuard and audit.
    /// Generates and executes tabular INSERT batches lazily in chunks (keeping only the first 5
    /// statements for preview) so large imports never retain raw payload + parsed rows + all
    /// generated SQL strings simultaneously in RAM.
    pub async fn execute_import(&self, req: &ImportRequest) -> ZqlResult<ImportResult> {
        let profile = self.store.get_connection(req.connection_id)?;
        ExecutionGuard::check_readonly(&profile, StatementKind::Mutation)?;
        ExecutionGuard::check_production(&profile, req.production_confirmation.as_deref())?;

        let dialect = self
            .dialects
            .dialect_for(profile.db_type, &profile.jdbc_url);
        let use_tx = dialect.supports_transactions();

        if req.format == ImportFormat::Sql {
            let (statements, row_count) = self.generate_import_statements(req).await?;
            let mut has_ddl = false;
            let mut unscoped = Vec::new();
            let mut worst_kind = StatementKind::Mutation;
            for stmt in &statements {
                let parsed = SqlClassifier::parse_statement(stmt, profile.db_type);
                crate::execution_policy::validate_managed_parsed(&parsed, profile.db_type)?;
                if parsed.classified.detailed_kind == DetailedStatementKind::Ddl {
                    has_ddl = true;
                    worst_kind = StatementKind::Ddl;
                }
                if parsed.classified.is_unscoped_mutation {
                    unscoped.push(stmt.clone());
                }
            }
            ExecutionGuard::check_execution(
                &profile,
                worst_kind,
                req.production_confirmation.as_deref(),
                &unscoped,
                false,
            )?;

            let preview: Vec<String> = statements.iter().take(5).cloned().collect();
            if statements.is_empty() {
                return Ok(ImportResult {
                    statements_executed: 0,
                    rows_imported: 0,
                    rows_read: 0,
                    rows_skipped: 0,
                    generated_script_preview: preview,
                });
            }

            let (session, _tunnel) = self.pools.open_dedicated(profile.id).await?;
            self.pools.ensure_current(&profile)?;
            if let Some(ns) = req.schema_name.as_deref().filter(|s| !s.is_empty()) {
                session.activate_namespace(ns).await?;
            }
            if use_tx {
                session.begin_transaction().await?;
            }
            for stmt in &statements {
                if let Err(e) = session
                    .execute_update(stmt, &[], 120, CancellationToken::new())
                    .await
                {
                    if use_tx && !session.is_broken() {
                        let _ = tokio::time::timeout(
                            std::time::Duration::from_secs(10),
                            session.rollback_transaction(),
                        )
                        .await;
                    }
                    return Err(e);
                }
            }
            if use_tx {
                session.commit_transaction().await?;
            }

            if has_ddl {
                self.metadata.invalidate_connection(profile.id).await;
            }

            let actor = req.actor.as_deref().unwrap_or("desktop");
            let _ = self.store.append_audit_log(&NewAuditEvent {
                actor: actor.into(),
                action: "DATA_IMPORT_UPLOAD".into(),
                connection_id: Some(profile.id),
                target: Some(format!(
                    "connection:{} table:{}",
                    profile.id, req.table_name
                )),
                detail: Some(format!(
                    "format={:?}, conflict={:?}, rows={row_count}",
                    req.format, req.conflict_mode
                )),
                ..Default::default()
            });

            return Ok(ImportResult {
                statements_executed: statements.len(),
                rows_imported: row_count,
                rows_read: row_count,
                rows_skipped: 0,
                generated_script_preview: preview,
            });
        }

        // Tabular formats (CSV / JSON / XLSX): parse & validate once, then generate & execute
        // each batch on the fly without materializing a full `Vec<String>` of all INSERT statements.
        let payload = req.payload.clone();
        let format = req.format;
        let locale = zql_core::i18n::current_locale();
        let (headers, rows) = tokio::task::spawn_blocking(
            move || -> ZqlResult<(Vec<String>, Vec<Vec<CellValue>>)> {
                zql_core::i18n::with_locale(locale, || match format {
                    ImportFormat::Csv => parse_csv_rows(&payload),
                    ImportFormat::Json => parse_json_rows(&payload),
                    ImportFormat::Xlsx => {
                        let tbl = read_xlsx(&payload)?;
                        let headers: Vec<String> = tbl
                            .headers
                            .into_iter()
                            .map(|h| h.trim().to_string())
                            .collect();
                        let mut rows: Vec<Vec<CellValue>> = Vec::with_capacity(tbl.rows.len());
                        for (row_idx, r) in tbl.rows.into_iter().enumerate() {
                            if r.len() != headers.len() {
                                return Err(ZqlError::bad_request(
                                    format_xlsx_row_column_mismatch(
                                        row_idx + 1,
                                        r.len(),
                                        headers.len(),
                                    ),
                                ));
                            }
                            rows.push(
                                r.into_iter()
                                    .map(|opt| opt.map(CellValue::from).unwrap_or(CellValue::Null))
                                    .collect(),
                            );
                        }
                        Ok((headers, rows))
                    }
                    ImportFormat::Sql => unreachable!(),
                })
            },
        )
        .await
        .map_err(|e| ZqlError::internal(format!("Import parse task failed: {e}")))??;

        if headers.is_empty() || rows.is_empty() {
            return Ok(ImportResult {
                statements_executed: 0,
                rows_imported: 0,
                rows_read: 0,
                rows_skipped: 0,
                generated_script_preview: Vec::new(),
            });
        }

        let detail = self
            .metadata
            .object_detail_shared(profile.id, req.schema_name.as_deref(), &req.table_name)
            .await?;
        validate_import_headers_and_rows(&headers, &rows, &detail.columns, profile.db_type)?;

        let conflict = dialect
            .import_conflict_style(req.conflict_mode, &headers, &detail.primary_keys)
            .ok_or_else(|| {
                ZqlError::bad_request(format_import_conflict_unsupported(
                    profile.db_type,
                    req.conflict_mode,
                ))
            })?;

        let qualified = dialect.qualified_name(req.schema_name.as_deref(), &req.table_name);
        let col_list = headers
            .iter()
            .map(|h| dialect.quote_identifier(h))
            .collect::<Vec<_>>()
            .join(", ");
        let suffix = if conflict.conflict_clause.is_empty() {
            String::new()
        } else {
            format!(" {}", conflict.conflict_clause)
        };
        let batch_size = if dialect.supports_multi_row_values() {
            100
        } else {
            1
        };
        let rows_read = rows.len();

        let (session, _tunnel) = self.pools.open_dedicated(profile.id).await?;
        self.pools.ensure_current(&profile)?;
        if use_tx {
            session.begin_transaction().await?;
        }

        let mut statements_executed = 0usize;
        let mut rows_imported = 0usize;
        let mut rows_skipped = 0usize;
        let mut preview = Vec::with_capacity(5);
        let mut stmt_buf = String::with_capacity(4096);

        for chunk in rows.chunks(batch_size) {
            stmt_buf.clear();
            stmt_buf.push_str(&conflict.insert_keyword);
            stmt_buf.push(' ');
            stmt_buf.push_str(&qualified);
            stmt_buf.push_str(" (");
            stmt_buf.push_str(&col_list);
            stmt_buf.push_str(") ");
            stmt_buf.push_str(&conflict.values_keyword);
            stmt_buf.push(' ');
            for (r_idx, r) in chunk.iter().enumerate() {
                if r_idx > 0 {
                    stmt_buf.push_str(", ");
                }
                stmt_buf.push('(');
                for i in 0..headers.len() {
                    if i > 0 {
                        stmt_buf.push_str(", ");
                    }
                    let lit = dialect.script_literal(r.get(i).unwrap_or(&CellValue::Null));
                    stmt_buf.push_str(&lit);
                }
                stmt_buf.push(')');
            }
            stmt_buf.push_str(&suffix);

            if preview.len() < 5 {
                preview.push(stmt_buf.clone());
            }
            let affected = match session
                .execute_update(&stmt_buf, &[], 120, CancellationToken::new())
                .await
            {
                Ok(n) => n,
                Err(e) => {
                    if use_tx && !session.is_broken() {
                        let _ = tokio::time::timeout(
                            std::time::Duration::from_secs(10),
                            session.rollback_transaction(),
                        )
                        .await;
                    }
                    return Err(e);
                }
            };
            let chunk_len = chunk.len();
            // ClickHouse HTTP INSERT 恒返 0；JDBC 未知行数返回负值；MySQL UPSERT/REPLACE 更新可能计 2，故按批大小封顶。
            let batch_imported = if profile.db_type == zql_core::DbType::ClickHouse || affected < 0
            {
                chunk_len
            } else {
                (affected as usize).min(chunk_len)
            };
            let batch_skipped = if req.conflict_mode == ImportConflictMode::Skip {
                chunk_len.saturating_sub(batch_imported)
            } else {
                0
            };
            rows_imported = rows_imported.saturating_add(batch_imported);
            rows_skipped = rows_skipped.saturating_add(batch_skipped);
            statements_executed += 1;
        }
        if use_tx {
            session.commit_transaction().await?;
        }

        let actor = req.actor.as_deref().unwrap_or("desktop");
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "DATA_IMPORT_UPLOAD".into(),
            connection_id: Some(profile.id),
            target: Some(format!("connection:{} table:{}", profile.id, req.table_name)),
            detail: Some(format!(
                "format={:?}, conflict={:?}, read={rows_read}, imported={rows_imported}, skipped={rows_skipped}",
                req.format, req.conflict_mode
            )),
            ..Default::default()
        });

        Ok(ImportResult {
            statements_executed,
            rows_imported,
            rows_read,
            rows_skipped,
            generated_script_preview: preview,
        })
    }
}

/// Join batch import statements using the target dialect's statement separator
/// (`\nGO` for SQL Server, `;` for standard SQL dialects).
pub fn join_import_script(dialect: &dyn DatabaseDialect, statements: &[String]) -> String {
    if statements.is_empty() {
        return String::new();
    }
    let sep = dialect.script_statement_separator();
    let delimiter = format!("{sep}\n");
    let mut script = statements.join(&delimiter);
    script.push_str(sep);
    script
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ImportIntRange {
    Signed64,
    Unsigned64,
}

fn unwrap_clickhouse_type_wrapper(upper: &str) -> &str {
    let mut cur = upper.trim();
    loop {
        if let Some(inner) = cur
            .strip_prefix("NULLABLE(")
            .and_then(|s| s.strip_suffix(')'))
        {
            cur = inner.trim();
            continue;
        }
        if let Some(inner) = cur
            .strip_prefix("LOWCARDINALITY(")
            .and_then(|s| s.strip_suffix(')'))
        {
            cur = inner.trim();
            continue;
        }
        return cur;
    }
}

fn classify_import_int_range(db_type: DbType, type_name: &str) -> Option<ImportIntRange> {
    let upper = type_name.trim().to_ascii_uppercase();
    if upper.is_empty() {
        return None;
    }
    match db_type {
        DbType::Sqlite => {
            // SQLite 3.1 type affinity rule 1: any declared type containing "INT" has INTEGER
            // affinity and stores integers strictly as signed i64 (values outside i64 silently
            // turn into lossy REAL in non-PK columns).
            if upper.contains("INT") {
                Some(ImportIntRange::Signed64)
            } else {
                None
            }
        }
        DbType::ClickHouse => match unwrap_clickhouse_type_wrapper(&upper) {
            "UINT8" | "UINT16" | "UINT32" | "UINT64" => Some(ImportIntRange::Unsigned64),
            "INT8" | "INT16" | "INT32" | "INT64" => Some(ImportIntRange::Signed64),
            _ => None,
        },
        DbType::MySql | DbType::MariaDb | DbType::OceanBaseMySql => {
            let base = upper.split(['(', ' ']).next().unwrap_or("").trim();
            if matches!(
                base,
                "TINYINT" | "SMALLINT" | "MEDIUMINT" | "INT" | "INTEGER" | "BIGINT"
            ) {
                if upper.contains("UNSIGNED") {
                    Some(ImportIntRange::Unsigned64)
                } else {
                    Some(ImportIntRange::Signed64)
                }
            } else {
                None
            }
        }
        _ => {
            let base = upper.split(['(', ' ']).next().unwrap_or("").trim();
            if matches!(
                base,
                "TINYINT"
                    | "SMALLINT"
                    | "MEDIUMINT"
                    | "INT"
                    | "INTEGER"
                    | "BIGINT"
                    | "INT2"
                    | "INT4"
                    | "INT8"
                    | "SERIAL"
                    | "SMALLSERIAL"
                    | "BIGSERIAL"
                    | "BINARY_INTEGER"
                    | "PLS_INTEGER"
            ) {
                Some(ImportIntRange::Signed64)
            } else {
                None
            }
        }
    }
}

fn is_ascii_integer_literal(s: &str) -> bool {
    let digits = s
        .strip_prefix('+')
        .or_else(|| s.strip_prefix('-'))
        .unwrap_or(s);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

fn validate_import_headers_and_rows(
    headers: &[String],
    rows: &[Vec<CellValue>],
    table_columns: &[ColumnInfo],
    db_type: DbType,
) -> ZqlResult<()> {
    let mut seen = HashSet::with_capacity(headers.len());
    for (idx, h) in headers.iter().enumerate() {
        let trimmed = h.trim();
        if trimmed.is_empty() {
            return Err(ZqlError::bad_request(format_import_empty_header(idx + 1)));
        }
        if !seen.insert(trimmed.to_ascii_lowercase()) {
            return Err(ZqlError::bad_request(format_import_duplicate_header(
                trimmed,
            )));
        }
    }

    let col_map: HashMap<String, &ColumnInfo> = table_columns
        .iter()
        .map(|c| (c.name.to_ascii_lowercase(), c))
        .collect();
    if !table_columns.is_empty() {
        let unknown: Vec<&str> = headers
            .iter()
            .map(String::as_str)
            .filter(|h| !col_map.contains_key(&h.trim().to_ascii_lowercase()))
            .collect();
        if !unknown.is_empty() {
            return Err(ZqlError::bad_request(format_import_unknown_columns(
                &unknown,
            )));
        }
    }

    let header_int_guards: Vec<Option<(&ColumnInfo, ImportIntRange)>> = headers
        .iter()
        .map(|h| {
            let meta = col_map.get(&h.trim().to_ascii_lowercase()).copied()?;
            let range = classify_import_int_range(db_type, &meta.type_name)?;
            Some((meta, range))
        })
        .collect();

    for (row_idx, row) in rows.iter().enumerate() {
        if row.len() != headers.len() {
            return Err(ZqlError::bad_request(format_import_row_column_mismatch(
                row_idx + 1,
                row.len(),
                headers.len(),
            )));
        }
        for (col_idx, guard) in header_int_guards.iter().enumerate() {
            let Some((meta, range)) = guard else {
                continue;
            };
            match &row[col_idx] {
                CellValue::Int(n) => {
                    if *range == ImportIntRange::Unsigned64 && *n < 0 {
                        return Err(ZqlError::bad_request(format_import_integer_out_of_range(
                            row_idx + 1,
                            &meta.name,
                            &meta.type_name,
                            &n.to_string(),
                            db_type,
                        )));
                    }
                }
                CellValue::String(s) => {
                    let trimmed = s.trim();
                    if is_ascii_integer_literal(trimmed) {
                        let out_of_range = match range {
                            ImportIntRange::Signed64 => trimmed.parse::<i64>().is_err(),
                            ImportIntRange::Unsigned64 => trimmed.parse::<u64>().is_err(),
                        };
                        if out_of_range {
                            return Err(ZqlError::bad_request(format_import_integer_out_of_range(
                                row_idx + 1,
                                &meta.name,
                                &meta.type_name,
                                trimmed,
                                db_type,
                            )));
                        }
                    }
                }
                _ => {}
            }
        }
    }

    Ok(())
}

fn parse_csv_rows(bytes: &[u8]) -> ZqlResult<(Vec<String>, Vec<Vec<CellValue>>)> {
    // Strip optional UTF-8 BOM
    let slice = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let mut rdr = csv::ReaderBuilder::new().flexible(true).from_reader(slice);
    let headers: Vec<String> = rdr
        .headers()
        .map_err(|e| ZqlError::bad_request(format_csv_header_parse_failed(e)))?
        .iter()
        .map(|h| h.trim().to_string())
        .collect();
    let mut rows = Vec::new();
    for (idx, rec) in rdr.records().enumerate() {
        let record =
            rec.map_err(|e| ZqlError::bad_request(format_csv_row_parse_failed(idx + 1, e)))?;
        if record.len() != headers.len() {
            return Err(ZqlError::bad_request(format_csv_row_column_mismatch(
                idx + 1,
                record.len(),
                headers.len(),
            )));
        }
        let row: Vec<CellValue> = record
            .iter()
            .map(|field| {
                if field.is_empty() {
                    CellValue::Null
                } else {
                    CellValue::from(field)
                }
            })
            .collect();
        rows.push(row);
    }
    Ok((headers, rows))
}

/// Compact an already-validated JSON document by removing insignificant whitespace outside
/// strings while preserving every numeric literal (including integers exceeding `u64::MAX`) verbatim.
pub fn compact_validated_json(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_string = false;
    let mut escaped = false;
    for ch in raw.chars() {
        if in_string {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => {
                in_string = true;
                out.push(ch);
            }
            ' ' | '\t' | '\r' | '\n' => {}
            _ => out.push(ch),
        }
    }
    out
}

/// Convert a validated raw JSON token into [`CellValue`] without losing precision on integers
/// exceeding `i64::MAX` (e.g. `u64::MAX` / arbitrary-length integers stay exact decimal text,
/// including inside nested JSON objects/arrays).
pub fn json_raw_value_to_cell(raw: &serde_json::value::RawValue) -> ZqlResult<CellValue> {
    let s = raw.get().trim();
    if s == "null" {
        return Ok(CellValue::Null);
    }
    if s == "true" {
        return Ok(CellValue::Bool(true));
    }
    if s == "false" {
        return Ok(CellValue::Bool(false));
    }
    if s.starts_with('"') {
        let decoded: String = serde_json::from_str(s)
            .map_err(|e| ZqlError::bad_request(format_json_import_parse_failed(e)))?;
        return Ok(CellValue::from(decoded));
    }
    if s.starts_with('{') || s.starts_with('[') {
        let validated: Box<serde_json::value::RawValue> = serde_json::from_str(s)
            .map_err(|e| ZqlError::bad_request(format_json_import_parse_failed(e)))?;
        return Ok(CellValue::from(compact_validated_json(validated.get())));
    }
    // JSON number: parse signed i64 first; preserve unsigned u64 / out-of-range integers as exact
    // decimal text rather than lossy IEEE-754 f64; only convert decimals/exponents to f64.
    if let Ok(i) = s.parse::<i64>() {
        Ok(CellValue::Int(i))
    } else if !s.contains(['.', 'e', 'E']) {
        Ok(CellValue::from(s))
    } else if let Ok(f) = s.parse::<f64>()
        && f.is_finite()
    {
        Ok(CellValue::Float(f))
    } else {
        Ok(CellValue::from(s))
    }
}

fn parse_json_rows(bytes: &[u8]) -> ZqlResult<(Vec<String>, Vec<Vec<CellValue>>)> {
    let root: Box<serde_json::value::RawValue> = serde_json::from_slice(bytes)
        .map_err(|e| ZqlError::bad_request(format_json_import_parse_failed(e)))?;
    if !root.get().trim_start().starts_with('[') {
        return Err(ZqlError::bad_request(
            OpsMsg::JsonImportMustBeObjectArray.text(),
        ));
    }
    let arr: Vec<Box<serde_json::value::RawValue>> = serde_json::from_str(root.get())
        .map_err(|e| ZqlError::bad_request(format_json_import_parse_failed(e)))?;

    let mut objects: Vec<std::collections::BTreeMap<String, Box<serde_json::value::RawValue>>> =
        Vec::with_capacity(arr.len());
    let mut headers = Vec::new();
    let mut seen_headers = std::collections::HashSet::new();
    for (idx, item) in arr.iter().enumerate() {
        if !item.get().trim_start().starts_with('{') {
            return Err(ZqlError::bad_request(format_json_element_not_object(
                idx + 1,
            )));
        }
        let obj: std::collections::BTreeMap<String, Box<serde_json::value::RawValue>> =
            serde_json::from_str(item.get())
                .map_err(|e| ZqlError::bad_request(format_json_import_parse_failed(e)))?;
        for k in obj.keys() {
            if seen_headers.insert(k.clone()) {
                headers.push(k.clone());
            }
        }
        objects.push(obj);
    }

    let mut rows = Vec::with_capacity(objects.len());
    for (idx, obj) in objects.iter().enumerate() {
        if obj.len() != headers.len() {
            return Err(ZqlError::bad_request(format_json_record_field_mismatch(
                idx + 1,
                obj.len(),
                headers.len(),
            )));
        }
        let mut row = Vec::with_capacity(headers.len());
        for h in &headers {
            match obj.get(h) {
                None => row.push(CellValue::Null),
                Some(raw) => row.push(json_raw_value_to_cell(raw)?),
            }
        }
        rows.push(row);
    }
    Ok((headers, rows))
}

#[cfg(test)]
mod tests {
    use super::*;
    use zql_core::DbType;

    #[test]
    fn join_import_script_uses_dialect_separator_for_sqlserver_and_mysql() {
        let reg = DialectRegistry::new();
        let mssql = reg.dialect_for(DbType::SqlServer, "");
        let mysql = reg.dialect_for(DbType::MySql, "");
        let stmts = vec![
            "INSERT INTO [t] ([id]) VALUES (1)".to_string(),
            "INSERT INTO [t] ([id]) VALUES (2)".to_string(),
        ];
        assert_eq!(
            join_import_script(mssql.as_ref(), &stmts),
            "INSERT INTO [t] ([id]) VALUES (1)\nGO\nINSERT INTO [t] ([id]) VALUES (2)\nGO"
        );
        assert_eq!(
            join_import_script(mysql.as_ref(), &stmts),
            "INSERT INTO [t] ([id]) VALUES (1);\nINSERT INTO [t] ([id]) VALUES (2);"
        );
    }

    #[test]
    fn csv_and_json_parsers_reject_mismatched_column_counts() {
        use zql_core::ErrorCode;
        use zql_core::i18n::{Locale, contains_cjk, with_locale};

        let bad_csv = b"id,name\n1,Alice,Extra\n";
        let bad_json = br#"[{"id":1,"name":"Alice"},{"id":2}]"#;
        for &loc in Locale::ALL {
            with_locale(loc, || {
                let err = parse_csv_rows(bad_csv).unwrap_err();
                assert_eq!(err.code, ErrorCode::BadRequest);
                assert_eq!(err.message, format_csv_row_column_mismatch(1, 3, 2));
                let err2 = parse_json_rows(bad_json).unwrap_err();
                assert_eq!(err2.code, ErrorCode::BadRequest);
                assert_eq!(err2.message, format_json_record_field_mismatch(2, 1, 2));
                if loc == Locale::En {
                    assert!(!contains_cjk(&err.message));
                    assert!(!contains_cjk(&err2.message));
                }
            });
        }
    }

    #[cfg(feature = "driver-clickhouse")]
    #[tokio::test]
    async fn import_respects_dialect_transaction_capability_on_clickhouse() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;
        use zql_core::{ConnectionRequest, DriverMode, Environment};

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let captured = std::sync::Arc::new(tokio::sync::Mutex::new(Vec::<String>::new()));
        let captured_bg = captured.clone();

        let server = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let cap = captured_bg.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]).to_string();
                    cap.lock().await.push(req.clone());
                    let body = if req.contains("system.columns") {
                        r#"{"meta":[{"name":"name","type":"String"},{"name":"type","type":"String"},{"name":"is_in_primary_key","type":"UInt8"},{"name":"default_expression","type":"String"},{"name":"comment","type":"String"}],"data":[["id","Int64",1,"",""],["name","String",0,"",""]]}"#
                    } else if req.contains("FORMAT JSONCompact") {
                        r#"{"meta":[],"data":[]}"#
                    } else {
                        "1\n"
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                });
            }
        });

        let store = Arc::new(Store::open_in_memory("import-ch-tx-key").unwrap());
        let dialects = Arc::new(DialectRegistry::new());
        let pools = Arc::new(PoolRegistry::new(store.clone()));
        let metadata = Arc::new(MetadataCacheService::new(
            store.clone(),
            pools.clone(),
            dialects.clone(),
        ));
        let svc = DataImportService::new(store.clone(), pools, dialects, metadata);
        let ch = store
            .create_connection(&ConnectionRequest {
                name: "ch-import".into(),
                db_type: DbType::ClickHouse,
                jdbc_url: format!("jdbc:clickhouse://127.0.0.1:{port}/default"),
                username: "default".into(),
                password: None,
                environment: Environment::Dev,
                readonly: false,
                driver_mode: DriverMode::Native,
                group_name: None,
                tags: None,
                default_schema: Some("default".into()),
                init_sql: None,
                description: None,
                ssh: None,
            })
            .unwrap();

        let result = svc
            .execute_import(&ImportRequest {
                connection_id: ch.id,
                schema_name: Some("default".into()),
                table_name: "events".into(),
                format: ImportFormat::Csv,
                conflict_mode: ImportConflictMode::default(),
                payload: b"id,name\n1,alpha\n".to_vec(),
                production_confirmation: None,
                actor: Some("tester".into()),
            })
            .await
            .unwrap();
        server.abort();

        assert_eq!(result.rows_imported, 1);
        let reqs = captured.lock().await;
        assert!(
            reqs.iter().any(|r| r.contains("INSERT INTO")),
            "expected INSERT to ClickHouse: {reqs:?}"
        );
        assert!(
            !reqs.iter().any(|r| {
                let u = r.to_ascii_uppercase();
                u.contains("BEGIN") || u.contains("COMMIT") || u.contains("ROLLBACK")
            }),
            "ClickHouse import must not emit BEGIN/COMMIT/ROLLBACK (P2-15): {reqs:?}"
        );
    }

    #[tokio::test]
    async fn json_import_preserves_large_unsigned_integers_and_skip_counts_actual_inserts() {
        use zql_core::{ConnectionRequest, DriverMode, Environment};

        let dir =
            std::env::temp_dir().join(format!("zql-import-reg-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("import.db");

        let store = Arc::new(Store::open_in_memory("import-reg-key").unwrap());
        let dialects = Arc::new(DialectRegistry::new());
        let pools = Arc::new(PoolRegistry::new(store.clone()));
        let metadata = Arc::new(MetadataCacheService::new(
            store.clone(),
            pools.clone(),
            dialects.clone(),
        ));
        let svc = DataImportService::new(store.clone(), pools.clone(), dialects, metadata);
        let conn = store
            .create_connection(&ConnectionRequest {
                name: "sqlite-import".into(),
                db_type: DbType::Sqlite,
                jdbc_url: format!("jdbc:sqlite:{}", db_path.display()),
                username: String::new(),
                password: None,
                environment: Environment::Dev,
                readonly: false,
                driver_mode: DriverMode::Native,
                group_name: None,
                tags: None,
                default_schema: Some("main".into()),
                init_sql: None,
                description: None,
                ssh: None,
            })
            .unwrap();

        {
            let pooled = pools.borrow(conn.id).await.unwrap();
            pooled
                .session()
                .execute_update(
                    "CREATE TABLE big_ids (id TEXT PRIMARY KEY)",
                    &[],
                    10,
                    CancellationToken::new(),
                )
                .await
                .unwrap();
            pooled
                .session()
                .execute_update(
                    "CREATE TABLE skip_items (id INTEGER PRIMARY KEY)",
                    &[],
                    10,
                    CancellationToken::new(),
                )
                .await
                .unwrap();
            pooled
                .session()
                .execute_update(
                    "INSERT INTO skip_items VALUES (1)",
                    &[],
                    10,
                    CancellationToken::new(),
                )
                .await
                .unwrap();
        }

        // #09: large unsigned integer > i64::MAX stays lossless in preview & readback
        let big_req = ImportRequest {
            connection_id: conn.id,
            schema_name: Some("main".into()),
            table_name: "big_ids".into(),
            format: ImportFormat::Json,
            conflict_mode: ImportConflictMode::Insert,
            payload: br#"[{"id":18446744073709551615},{"id":-9223372036854775809}]"#.to_vec(),
            production_confirmation: None,
            actor: Some("tester".into()),
        };
        let (preview_stmts, preview_rows) = svc.generate_import_statements(&big_req).await.unwrap();
        assert_eq!(preview_rows, 2);
        assert!(
            preview_stmts[0].contains("'18446744073709551615'"),
            "preview: {:?}",
            preview_stmts
        );
        let big_res = svc.execute_import(&big_req).await.unwrap();
        assert_eq!(big_res.rows_read, 2);
        assert_eq!(big_res.rows_imported, 2);
        assert_eq!(big_res.rows_skipped, 0);
        {
            let pooled = pools.borrow(conn.id).await.unwrap();
            let q = pooled
                .session()
                .execute_query(
                    "SELECT id FROM big_ids ORDER BY id",
                    &[],
                    10,
                    10,
                    CancellationToken::new(),
                )
                .await
                .unwrap();
            assert_eq!(
                q.rows.into_vec_rows(),
                vec![
                    vec![CellValue::from("-9223372036854775809")],
                    vec![CellValue::from("18446744073709551615")],
                ]
            );
        }

        // #18: SKIP conflict mode counts actual inserted rows vs skipped rows (JSON & CSV)
        let skip_json = svc
            .execute_import(&ImportRequest {
                connection_id: conn.id,
                schema_name: Some("main".into()),
                table_name: "skip_items".into(),
                format: ImportFormat::Json,
                conflict_mode: ImportConflictMode::Skip,
                payload: br#"[{"id":1},{"id":2}]"#.to_vec(),
                production_confirmation: None,
                actor: Some("tester".into()),
            })
            .await
            .unwrap();
        assert_eq!(skip_json.rows_read, 2);
        assert_eq!(skip_json.rows_imported, 1);
        assert_eq!(skip_json.rows_skipped, 1);

        let skip_csv = svc
            .execute_import(&ImportRequest {
                connection_id: conn.id,
                schema_name: Some("main".into()),
                table_name: "skip_items".into(),
                format: ImportFormat::Csv,
                conflict_mode: ImportConflictMode::Skip,
                payload: b"id\n1\n2\n3\n".to_vec(),
                production_confirmation: None,
                actor: Some("tester".into()),
            })
            .await
            .unwrap();
        assert_eq!(skip_csv.rows_read, 3);
        assert_eq!(skip_csv.rows_imported, 1);
        assert_eq!(skip_csv.rows_skipped, 2);

        // #09 (a): nested JSON objects & arrays preserve arbitrary-precision integers verbatim
        {
            let pooled = pools.borrow(conn.id).await.unwrap();
            pooled
                .session()
                .execute_update(
                    "CREATE TABLE json_nested (id INTEGER PRIMARY KEY, doc TEXT, arr TEXT)",
                    &[],
                    10,
                    CancellationToken::new(),
                )
                .await
                .unwrap();
            pooled
                .session()
                .execute_update(
                    "CREATE TABLE int_limits (id INTEGER PRIMARY KEY, val INTEGER)",
                    &[],
                    10,
                    CancellationToken::new(),
                )
                .await
                .unwrap();
        }
        let nested_payload = br#"[{"id":1,"doc":{"big": 18446744073709551615123, "neg": -922337203685477580999, "label": "a : b \"c\""},"arr":[18446744073709551615123, 2]}]"#.to_vec();
        let nested_res = svc
            .execute_import(&ImportRequest {
                connection_id: conn.id,
                schema_name: Some("main".into()),
                table_name: "json_nested".into(),
                format: ImportFormat::Json,
                conflict_mode: ImportConflictMode::Insert,
                payload: nested_payload,
                production_confirmation: None,
                actor: Some("tester".into()),
            })
            .await
            .unwrap();
        assert_eq!(nested_res.rows_imported, 1);
        {
            let pooled = pools.borrow(conn.id).await.unwrap();
            let q = pooled
                .session()
                .execute_query(
                    "SELECT doc, arr FROM json_nested WHERE id = 1",
                    &[],
                    10,
                    10,
                    CancellationToken::new(),
                )
                .await
                .unwrap();
            assert_eq!(
                q.rows[0][0],
                CellValue::from(
                    r#"{"big":18446744073709551615123,"neg":-922337203685477580999,"label":"a : b \"c\""}"#
                )
            );
            assert_eq!(q.rows[0][1], CellValue::from("[18446744073709551615123,2]"));
        }

        // #09 (b): SQLite non-PK INTEGER column rejects > i64::MAX before transaction (0 rows written)
        let overflow_err = svc
            .execute_import(&ImportRequest {
                connection_id: conn.id,
                schema_name: Some("main".into()),
                table_name: "int_limits".into(),
                format: ImportFormat::Json,
                conflict_mode: ImportConflictMode::Insert,
                payload: br#"[{"id":1,"val":42},{"id":2,"val":18446744073709551615}]"#.to_vec(),
                production_confirmation: None,
                actor: Some("tester".into()),
            })
            .await
            .unwrap_err();
        assert_eq!(overflow_err.code, zql_core::ErrorCode::BadRequest);
        {
            let pooled = pools.borrow(conn.id).await.unwrap();
            let q = pooled
                .session()
                .execute_query(
                    "SELECT COUNT(*) FROM int_limits",
                    &[],
                    10,
                    10,
                    CancellationToken::new(),
                )
                .await
                .unwrap();
            assert_eq!(q.rows[0][0], CellValue::Int(0));
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_integer_range_validation_respects_dialect_signed_unsigned_and_decimal_columns() {
        let mk_col = |name: &str, ty: &str| ColumnInfo {
            name: name.into(),
            type_name: ty.into(),
            column_size: None,
            decimal_digits: None,
            nullable: true,
            default_value: None,
            primary_key: false,
            auto_increment: false,
            remarks: None,
            extra: None,
            generated_expression: None,
        };

        // MySQL BIGINT UNSIGNED accepts u64::MAX, rejects u64::MAX + 1 and negative values
        let mysql_cols = vec![
            mk_col("u_id", "BIGINT(20) UNSIGNED"),
            mk_col("s_id", "BIGINT"),
            mk_col("dec_val", "DECIMAL(30,0)"),
        ];
        let headers = vec!["u_id".into(), "s_id".into(), "dec_val".into()];
        assert!(
            validate_import_headers_and_rows(
                &headers,
                &[vec![
                    CellValue::from("18446744073709551615"),
                    CellValue::Int(i64::MAX),
                    CellValue::from("18446744073709551615123"),
                ]],
                &mysql_cols,
                DbType::MySql,
            )
            .is_ok()
        );
        assert!(
            validate_import_headers_and_rows(
                &headers,
                &[vec![
                    CellValue::Int(-1),
                    CellValue::Int(1),
                    CellValue::from("1"),
                ]],
                &mysql_cols,
                DbType::MySql,
            )
            .is_err()
        );
        assert!(
            validate_import_headers_and_rows(
                &headers,
                &[vec![
                    CellValue::from("18446744073709551616"),
                    CellValue::Int(1),
                    CellValue::from("1"),
                ]],
                &mysql_cols,
                DbType::MySql,
            )
            .is_err()
        );
        assert!(
            validate_import_headers_and_rows(
                &headers,
                &[vec![
                    CellValue::Int(1),
                    CellValue::from("18446744073709551615"),
                    CellValue::from("1"),
                ]],
                &mysql_cols,
                DbType::MySql,
            )
            .is_err()
        );

        // ClickHouse Nullable(UInt64) vs Int64 vs UInt128
        let ch_cols = vec![
            mk_col("u64_col", "Nullable(UInt64)"),
            mk_col("i64_col", "Int64"),
            mk_col("u128_col", "UInt128"),
        ];
        let ch_headers = vec!["u64_col".into(), "i64_col".into(), "u128_col".into()];
        assert!(
            validate_import_headers_and_rows(
                &ch_headers,
                &[vec![
                    CellValue::from("18446744073709551615"),
                    CellValue::Int(-5),
                    CellValue::from("18446744073709551615999"),
                ]],
                &ch_cols,
                DbType::ClickHouse,
            )
            .is_ok()
        );
        assert!(
            validate_import_headers_and_rows(
                &ch_headers,
                &[vec![
                    CellValue::Int(1),
                    CellValue::from("18446744073709551615"),
                    CellValue::from("1"),
                ]],
                &ch_cols,
                DbType::ClickHouse,
            )
            .is_err()
        );
    }
}
