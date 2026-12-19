use crate::coordinator::{BackgroundTaskCoordinator, OperationKind};
use crate::diff::is_binary_or_lob;
use chrono::Utc;
use mdd_core::{
    CellValue, ErrorCode, ExecutionGuard, ImportConflictMode, MddError, MddResult, StatementKind,
};
use mdd_dialects::{DialectRegistry, SqlClassifier};
use mdd_engine::EngineHub;
use mdd_store::{NewAuditEvent, Store};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Instant;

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

/// Direct cross-connection streaming data transfer (no CSV intermediate so `NULL` vs `""` is strictly preserved;
/// binary columns are explicitly rejected; booleans serialized as `'1'`/`'0'`; audit written on both connections).
pub struct DataTransferService {
    store: Arc<Store>,
    engine: Arc<EngineHub>,
    dialects: Arc<DialectRegistry>,
    coordinator: Arc<BackgroundTaskCoordinator>,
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

    pub async fn transfer(&self, req: &DataTransferRequest) -> MddResult<DataTransferResult> {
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

        let src_dialect = self.dialects.dialect_for(src_profile.db_type, &src_profile.jdbc_url);
        let dst_dialect = self.dialects.dialect_for(dst_profile.db_type, &dst_profile.jdbc_url);

        let read_sql = if let Some(sql) = req.source_sql.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let trimmed = sql.trim_end_matches(';');
            if !SqlClassifier::is_readonly_query(trimmed, src_profile.db_type) {
                return Err(MddError::forbidden(
                    ErrorCode::ReadonlyQueryRequired,
                    "跨连接传输源 SQL 必须是单条只读查询语句。",
                ));
            }
            trimmed.to_string()
        } else if let Some(tbl) = req.source_table.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let q = src_dialect.qualified_name(req.source_schema.as_deref(), tbl);
            format!("SELECT * FROM {q}")
        } else {
            return Err(MddError::bad_request("必须指定源表或源查询 SQL。"));
        };

        let dst_detail = self
            .engine
            .metadata
            .object_detail(dst_profile.id, req.target_schema.as_deref(), &req.target_table)
            .await?;

        let op_id = format!("transfer:{}:{}:{}", src_profile.id, dst_profile.id, Utc::now().timestamp_millis());
        let op_guard = self
            .coordinator
            .register_guarded(
                &op_id,
                OperationKind::DataTransfer,
                Some(dst_profile.id),
                format!("传输到 {}", req.target_table),
                100,
            )
            .await?;
        let cancel = op_guard.cancel_token();

        let started = Instant::now();
        let src_pooled = self.engine.pools.borrow(src_profile.id).await?;
        let raw = src_pooled
            .session()
            .execute_query(&read_sql, &[], 0, 1800, cancel.clone())
            .await?;

        // Reject binary columns explicitly by name
        for col in &raw.columns {
            if col.type_name.as_deref().is_some_and(is_binary_or_lob) {
                self.coordinator.finish(&op_id).await;
                return Err(MddError::bad_request(format!(
                    "跨连接数据传输暂不支持二进制/大对象列「{}」（请改用「数据库转换」）。",
                    col.label
                )));
            }
        }

        // Match columns by name against target table
        let dst_col_set: HashSet<String> = dst_detail
            .columns
            .iter()
            .map(|c| c.name.to_lowercase())
            .collect();
        let mut matched_indices = Vec::new();
        let mut matched_columns = Vec::new();
        let mut skipped_source_columns = Vec::new();
        for (i, col) in raw.columns.iter().enumerate() {
            if dst_col_set.contains(&col.label.to_lowercase()) {
                matched_indices.push(i);
                matched_columns.push(col.label.clone());
            } else {
                skipped_source_columns.push(col.label.clone());
            }
        }
        if matched_columns.is_empty() {
            self.coordinator.finish(&op_id).await;
            return Err(MddError::bad_request("源结果集与目标表没有任何同名列，请在源 SQL 中使用 AS 对齐列名。"));
        }

        let conflict = dst_dialect
            .import_conflict_style(req.conflict_mode, &matched_columns, &dst_detail.primary_keys)
            .ok_or_else(|| {
                MddError::bad_request(format!(
                    "{} 不支持导入冲突策略 {:?}。",
                    dst_profile.db_type.label(),
                    req.conflict_mode
                ))
            })?;

        let dst_qualified = dst_dialect.qualified_name(req.target_schema.as_deref(), &dst_detail.name);
        let col_list = matched_columns
            .iter()
            .map(|c| dst_dialect.quote_identifier(c))
            .collect::<Vec<_>>()
            .join(", ");
        let batch_size = if dst_dialect.supports_multi_row_values() { 100 } else { 1 };
        let total_rows = raw.rows.len();

        let (dst_session, _tunnel) = self.engine.pools.open_dedicated(dst_profile.id).await?;
        dst_session.begin_transaction().await?;
        let mut done = 0usize;

        for chunk in raw.rows.chunks(batch_size) {
            if cancel.is_cancelled() {
                let _ = dst_session.rollback_transaction().await;
                self.coordinator.finish(&op_id).await;
                return Err(MddError::new(409, ErrorCode::SqlCancelled, "数据传输已取消。"));
            }
            let tuples: Vec<String> = chunk
                .iter()
                .map(|row| {
                    let vals = matched_indices
                        .iter()
                        .map(|&idx| {
                            let val = row.get(idx).unwrap_or(&CellValue::Null);
                            // Portable boolean encoding `'1'` / `'0'` accepted by MySQL/PG/MSSQL/Oracle/SQLite
                            match val {
                                CellValue::Bool(b) => if *b { "'1'".into() } else { "'0'".into() },
                                other => dst_dialect.script_literal(other),
                            }
                        })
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
            let stmt = format!(
                "{} {dst_qualified} ({col_list}) {} {}{suffix}",
                conflict.insert_keyword,
                conflict.values_keyword,
                tuples.join(", ")
            );
            if let Err(err) = dst_session
                .execute_update(&stmt, &[], 300, cancel.clone())
                .await
            {
                let _ = dst_session.rollback_transaction().await;
                self.coordinator.finish(&op_id).await;
                return Err(err);
            }
            done += chunk.len();
            self.coordinator
                .update_progress(&op_id, Some("WRITING"), done as u64, Some(total_rows.max(1) as u64))
                .await;
        }
        dst_session.commit_transaction().await?;
        op_guard.finish();

        // Audit on BOTH source (`DATA_TRANSFER_READ`) and target (`DATA_TRANSFER_PREPARE`)!
        let actor = req.actor.as_deref().unwrap_or("desktop");
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "DATA_TRANSFER_READ".into(),
            connection_id: Some(src_profile.id),
            target: Some(format!("connection:{} -> connection:{}", src_profile.id, dst_profile.id)),
            detail: Some(format!("rows={done}, targetTable={}", req.target_table)),
            ..Default::default()
        });
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "DATA_TRANSFER_PREPARE".into(),
            connection_id: Some(dst_profile.id),
            target: Some(format!("connection:{} table:{}", dst_profile.id, req.target_table)),
            detail: Some(format!("fromConnection={}, rows={done}", src_profile.id)),
            ..Default::default()
        });

        Ok(DataTransferResult {
            rows_transferred: done,
            matched_columns,
            skipped_source_columns,
            elapsed_ms: started.elapsed().as_millis() as u64,
        })
    }
}
