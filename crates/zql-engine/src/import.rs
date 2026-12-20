use crate::metadata::MetadataCacheService;
use crate::pool::PoolRegistry;
use crate::sql::classify_sql_batch;
use zql_core::xlsx::read_xlsx;
use zql_core::{
    CellValue, ExecutionGuard, ImportConflictMode, ZqlError, ZqlResult, StatementKind,
};
use zql_dialects::{DetailedStatementKind, DialectRegistry, SqlSplitter};
use zql_store::{NewAuditEvent, Store};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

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
    pub async fn generate_import_statements(&self, req: &ImportRequest) -> ZqlResult<(Vec<String>, usize)> {
        let profile = self.store.get_connection(req.connection_id)?;
        let dialect = self.dialects.dialect_for(profile.db_type, &profile.jdbc_url);

        if req.format == ImportFormat::Sql {
            let text = String::from_utf8(req.payload.clone())
                .map_err(|_| ZqlError::bad_request("SQL 导入文件不是有效的 UTF-8 文本。"))?;
            let spans = SqlSplitter::split(&text, profile.db_type, None);
            let stmts: Vec<String> = spans.into_iter().map(|s| s.sql).collect();
            let count = stmts.len();
            return Ok((stmts, count));
        }

        let (headers, rows) = match req.format {
            ImportFormat::Csv => parse_csv_rows(&req.payload)?,
            ImportFormat::Json => parse_json_rows(&req.payload)?,
            ImportFormat::Xlsx => {
                let tbl = read_xlsx(&req.payload)?;
                let rows: Vec<Vec<CellValue>> = tbl
                    .rows
                    .into_iter()
                    .map(|r| {
                        r.into_iter()
                            .map(|opt| opt.map(CellValue::String).unwrap_or(CellValue::Null))
                            .collect()
                    })
                    .collect();
                (tbl.headers, rows)
            }
            ImportFormat::Sql => unreachable!(),
        };

        if headers.is_empty() || rows.is_empty() {
            return Ok((vec![], 0));
        }

        let detail = self
            .metadata
            .object_detail(profile.id, req.schema_name.as_deref(), &req.table_name)
            .await?;
        let conflict = dialect
            .import_conflict_style(req.conflict_mode, &headers, &detail.primary_keys)
            .ok_or_else(|| {
                ZqlError::bad_request(format!(
                    "{} 不支持导入冲突策略 {:?}（或目标表缺少主键）。",
                    profile.db_type.label(),
                    req.conflict_mode
                ))
            })?;

        let qualified = dialect.qualified_name(req.schema_name.as_deref(), &req.table_name);
        let col_list = headers
            .iter()
            .map(|h| dialect.quote_identifier(h))
            .collect::<Vec<_>>()
            .join(", ");

        let batch_size = if dialect.supports_multi_row_values() { 100 } else { 1 };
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

    /// Execute CSV/JSON/XLSX/SQL import inside a transaction with ExecutionGuard and audit.
    pub async fn execute_import(&self, req: &ImportRequest) -> ZqlResult<ImportResult> {
        let profile = self.store.get_connection(req.connection_id)?;
        ExecutionGuard::check_readonly(&profile, StatementKind::Mutation)?;
        ExecutionGuard::check_production(&profile, req.production_confirmation.as_deref())?;

        let (statements, row_count) = self.generate_import_statements(req).await?;
        let mut has_ddl = false;
        if req.format == ImportFormat::Sql {
            let mut unscoped = Vec::new();
            let mut worst_kind = StatementKind::Mutation;
            for stmt in &statements {
                let (cls, stmt_unscoped, _) = classify_sql_batch(stmt, profile.db_type);
                if cls.detailed_kind == DetailedStatementKind::Ddl {
                    has_ddl = true;
                    worst_kind = StatementKind::Ddl;
                }
                unscoped.extend(stmt_unscoped);
            }
            ExecutionGuard::check_execution(
                &profile,
                worst_kind,
                req.production_confirmation.as_deref(),
                &unscoped,
                false,
            )?;
        }

        let preview: Vec<String> = statements.iter().take(5).cloned().collect();
        if statements.is_empty() {
            return Ok(ImportResult {
                statements_executed: 0,
                rows_imported: 0,
                generated_script_preview: preview,
            });
        }

        let (session, _tunnel) = self.pools.open_dedicated(profile.id).await?;
        session.begin_transaction().await?;
        for stmt in &statements {
            if let Err(e) = session
                .execute_update(stmt, &[], 120, CancellationToken::new())
                .await
            {
                let _ = session.rollback_transaction().await;
                return Err(e);
            }
        }
        session.commit_transaction().await?;

        if has_ddl {
            self.metadata.invalidate_connection(profile.id).await;
        }

        let actor = req.actor.as_deref().unwrap_or("desktop");
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "DATA_IMPORT_UPLOAD".into(),
            connection_id: Some(profile.id),
            target: Some(format!("connection:{} table:{}", profile.id, req.table_name)),
            detail: Some(format!(
                "format={:?}, conflict={:?}, rows={row_count}",
                req.format, req.conflict_mode
            )),
            ..Default::default()
        });

        Ok(ImportResult {
            statements_executed: statements.len(),
            rows_imported: row_count,
            generated_script_preview: preview,
        })
    }
}

fn parse_csv_rows(bytes: &[u8]) -> ZqlResult<(Vec<String>, Vec<Vec<CellValue>>)> {
    // Strip optional UTF-8 BOM
    let slice = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let mut rdr = csv::ReaderBuilder::new().from_reader(slice);
    let headers: Vec<String> = rdr
        .headers()
        .map_err(|e| ZqlError::bad_request(format!("解析 CSV 表头失败：{e}")))?
        .iter()
        .map(|h| h.trim().to_string())
        .collect();
    let mut rows = Vec::new();
    for rec in rdr.records() {
        let record = rec.map_err(|e| ZqlError::bad_request(format!("解析 CSV 行失败：{e}")))?;
        let row: Vec<CellValue> = record
            .iter()
            .map(|field| {
                if field.is_empty() {
                    CellValue::Null
                } else {
                    CellValue::String(field.to_string())
                }
            })
            .collect();
        rows.push(row);
    }
    Ok((headers, rows))
}

fn parse_json_rows(bytes: &[u8]) -> ZqlResult<(Vec<String>, Vec<Vec<CellValue>>)> {
    let parsed: serde_json::Value = serde_json::from_slice(bytes)
        .map_err(|e| ZqlError::bad_request(format!("解析 JSON 导入文件失败：{e}")))?;
    let arr = parsed
        .as_array()
        .ok_or_else(|| ZqlError::bad_request("JSON 导入必须是对象数组。"))?;
    let mut headers = Vec::new();
    for item in arr {
        if let Some(obj) = item.as_object() {
            for k in obj.keys() {
                if !headers.contains(k) {
                    headers.push(k.clone());
                }
            }
        }
    }
    let mut rows = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(obj) = item.as_object() else { continue };
        let row = headers
            .iter()
            .map(|h| match obj.get(h) {
                None | Some(serde_json::Value::Null) => CellValue::Null,
                Some(serde_json::Value::Bool(b)) => CellValue::Bool(*b),
                Some(serde_json::Value::Number(n)) => {
                    if let Some(i) = n.as_i64() {
                        CellValue::Int(i)
                    } else if let Some(f) = n.as_f64() {
                        CellValue::Float(f)
                    } else {
                        CellValue::String(n.to_string())
                    }
                }
                Some(serde_json::Value::String(s)) => CellValue::String(s.clone()),
                Some(other) => CellValue::String(other.to_string()),
            })
            .collect();
        rows.push(row);
    }
    Ok((headers, rows))
}
