//! Heterogeneous database migration engine supporting all 11 dialects,
//! Direct Online migration, Export `.zqlpkg` artifact, Import `.zqlpkg` artifact,
//! concurrent multi-table execution (default 4, max 8), resumable `retry_failed`,
//! LOB-aware batching (max 1000 rows / 32 MiB), L1/L2/L3_FULL_HASH verification,
//! and Markdown report generation.

mod artifacts;
mod overlap;
pub mod package;
mod submit;
pub use submit::MigrationTask;

use crate::coordinator::{BackgroundTaskCoordinator, OperationKind};
use crate::i18n::migration as i18n;
use crate::i18n::migration::MigrationMsg;
use crate::storage::BackupStorageRegistry;
use chrono::{TimeZone, Utc};
use futures::stream::{self, StreamExt};
use package::{
    PackageManifest, PackageSchema, ZQLB_FORMAT_VERSION, ZqlPackageReader, ZqlPackageWriter,
    ZqlbCell,
};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;
use zql_core::schema_export_order::{ExportOrderEdge, ExportOrderNode, order_schema_export};
use zql_core::{
    CellValue, ColumnInfo, ConnectionProfile, DbType, Environment, ErrorCode, ExecutionGuard,
    ObjectDetail, ZqlError, ZqlResult,
};
use zql_dialects::DialectRegistry;
use zql_dialects::type_mapping::{CanonicalTypeKind, map_type_to_dialect, normalize_type};
use zql_engine::{DbSession, EngineHub, QueryBatch, SshTunnelGuard};
use zql_store::{
    MigrationArtifactRecord, MigrationItemRecord, MigrationJobRecord, NewAuditEvent, Store,
};

pub const DEFAULT_MIGRATION_CONCURRENCY: usize = 4;
pub const MAX_MIGRATION_CONCURRENCY: usize = 8;
pub const MAX_BATCH_ROWS: usize = 1000;
pub const MAX_BATCH_BYTES: usize = 32 * 1024 * 1024;
pub const MIGRATION_READ_CHUNK_SIZE: usize = 10_000;
pub const MIGRATION_STREAM_BATCH_SIZE: usize = 2_000;
pub const MIGRATION_TX_COMMIT_ROWS: u64 = 2_000;
pub const ORACLE_INSERT_ALL_MAX_ROWS: usize = 50;
pub const ORACLE_INSERT_ALL_MAX_BYTES: usize = 256 * 1024;
pub const ORACLE_INSERT_ALL_MAX_CELL_BYTES: usize = 4_000;
pub const ORACLE_INSERT_ALL_MAX_RAW_BYTES: usize = 2_000;
pub const L2_SAMPLE_LIMIT: usize = 100;

/// Conflict handling policy when a target table already exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MigrationConflictMode {
    Fail,
    Skip,
    Truncate,
    Recreate,
}

impl MigrationConflictMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Fail => "FAIL",
            Self::Skip => "SKIP",
            Self::Truncate => "TRUNCATE",
            Self::Recreate => "RECREATE",
        }
    }
}

/// Identifier case normalization policy when translating identifiers across dialects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum IdentifierCasePolicy {
    #[default]
    Preserve,
    Lower,
    Upper,
}

impl IdentifierCasePolicy {
    pub fn apply(&self, ident: &str) -> String {
        match self {
            Self::Preserve => ident.to_string(),
            Self::Lower => ident.to_ascii_lowercase(),
            Self::Upper => ident.to_ascii_uppercase(),
        }
    }
}

/// Post-migration verification depth.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum VerificationLevel {
    None,
    #[default]
    L1Count,
    L2Sampled,
    L3FullHash,
}

impl VerificationLevel {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::None => "NONE",
            Self::L1Count => "L1",
            Self::L2Sampled => "L2",
            Self::L3FullHash => "L3_FULL_HASH",
        }
    }
}

fn default_true() -> bool {
    true
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn default_migration_concurrency() -> Option<usize> {
    Some(DEFAULT_MIGRATION_CONCURRENCY)
}

/// Shared migration options serialized into `migration_job.options_json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrationOptions {
    #[serde(default = "default_migration_concurrency")]
    pub concurrency: Option<usize>,
    #[serde(default)]
    pub identifier_case_policy: IdentifierCasePolicy,
    /// Optional per-column type override: key `"table.column"` -> target SQL type string.
    #[serde(default)]
    pub column_type_overrides: BTreeMap<String, String>,
    #[serde(default = "default_true")]
    pub create_indexes: bool,
    #[serde(default)]
    pub verification_level: VerificationLevel,
    #[serde(default)]
    pub production_confirmed: bool,
    /// Exact target connection name confirmation for production (PROD) connections.
    #[serde(default)]
    #[serde(skip_serializing)]
    pub production_confirmation: Option<String>,
    /// Production source confirmation (not persisted in job options JSON).
    #[serde(default, skip_serializing)]
    pub source_production_confirmation: Option<String>,
}

impl Default for MigrationOptions {
    fn default() -> Self {
        Self {
            concurrency: Some(DEFAULT_MIGRATION_CONCURRENCY),
            identifier_case_policy: IdentifierCasePolicy::Preserve,
            column_type_overrides: BTreeMap::new(),
            create_indexes: true,
            verification_level: VerificationLevel::L1Count,
            production_confirmed: false,
            production_confirmation: None,
            source_production_confirmation: None,
        }
    }
}

impl MigrationOptions {
    pub fn effective_concurrency(&self) -> usize {
        self.concurrency
            .unwrap_or(DEFAULT_MIGRATION_CONCURRENCY)
            .clamp(1, MAX_MIGRATION_CONCURRENCY)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrationDialectSupport {
    pub db_type: DbType,
    pub display_name: String,
    pub supports_source: bool,
    pub supports_target: bool,
    pub supports_artifact: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrationAssessRequest {
    pub source_connection_id: Option<i64>,
    pub source_artifact_id: Option<i64>,
    pub source_schema: Option<String>,
    pub target_connection_id: Option<i64>,
    pub target_db_type: Option<DbType>,
    pub target_schema: Option<String>,
    /// Optional subset of tables; empty = all base tables in source schema.
    #[serde(default)]
    pub tables: Vec<String>,
    #[serde(default)]
    pub options: MigrationOptions,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableAssessment {
    pub source_name: String,
    pub target_name: String,
    pub estimated_rows: Option<i64>,
    pub column_mappings: Vec<ColumnTypeMappingPreview>,
    pub target_create_ddl: String,
    pub target_index_ddls: Vec<String>,
    pub warnings: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocking_issues: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnTypeMappingPreview {
    pub source_column: String,
    pub target_column: String,
    pub source_type: String,
    pub canonical_kind: CanonicalTypeKind,
    pub target_type: String,
    pub overridden: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub is_generated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrationAssessment {
    pub source_db_type: DbType,
    pub target_db_type: DbType,
    pub source_schema: Option<String>,
    pub target_schema: Option<String>,
    pub execution_order: Vec<String>,
    pub cyclic_tables: Vec<String>,
    pub tables: Vec<TableAssessment>,
    pub program_object_warnings: Vec<String>,
    pub policy_warnings: Vec<String>,
    pub ready: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectMigrationRequest {
    pub source_connection_id: i64,
    pub source_schema: Option<String>,
    pub target_connection_id: i64,
    pub target_schema: Option<String>,
    #[serde(default)]
    pub tables: Vec<String>,
    pub conflict_mode: MigrationConflictMode,
    #[serde(default)]
    pub options: MigrationOptions,
    #[serde(default)]
    pub actor: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportArtifactRequest {
    pub source_connection_id: i64,
    pub source_schema: Option<String>,
    #[serde(default)]
    pub tables: Vec<String>,
    pub artifact_name: Option<String>,
    pub storage_profile_id: Option<i64>,
    pub remote_path: Option<String>,
    #[serde(default)]
    pub options: MigrationOptions,
    #[serde(default)]
    pub actor: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportArtifactRequest {
    pub artifact_id: i64,
    pub target_connection_id: i64,
    pub target_schema: Option<String>,
    #[serde(default)]
    pub tables: Vec<String>,
    pub conflict_mode: MigrationConflictMode,
    #[serde(default)]
    pub options: MigrationOptions,
    #[serde(default)]
    pub actor: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableVerificationResult {
    pub source_name: String,
    pub target_name: String,
    pub level: VerificationLevel,
    pub source_rows: u64,
    pub target_rows: u64,
    pub source_digest: Option<String>,
    pub target_digest: Option<String>,
    pub passed: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrationVerificationReport {
    pub job_id: i64,
    pub level: VerificationLevel,
    pub passed: bool,
    pub verified_at: String,
    pub tables: Vec<TableVerificationResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrationRunSummary {
    pub job: MigrationJobRecord,
    pub items: Vec<MigrationItemRecord>,
    pub artifact: Option<MigrationArtifactRecord>,
    pub verification: Option<MigrationVerificationReport>,
}

/// Core heterogeneous database migration engine.
pub struct MigrationEngine {
    store: Arc<Store>,
    dialects: Arc<DialectRegistry>,
    engine: Arc<EngineHub>,
    coordinator: Arc<BackgroundTaskCoordinator>,
}

impl MigrationEngine {
    pub fn new(
        store: Arc<Store>,
        dialects: Arc<DialectRegistry>,
        engine: Arc<EngineHub>,
        coordinator: Arc<BackgroundTaskCoordinator>,
    ) -> Self {
        Self {
            store,
            dialects,
            engine,
            coordinator,
        }
    }

    /// Return all 11 supported dialects and their migration capabilities.
    pub fn supported_dialects(&self) -> Vec<MigrationDialectSupport> {
        DbType::ALL
            .iter()
            .copied()
            .map(|db_type| MigrationDialectSupport {
                db_type,
                display_name: db_type.label().to_string(),
                supports_source: true,
                supports_target: true,
                supports_artifact: true,
            })
            .collect()
    }

    /// Assess source schema -> target dialect mappings, topological execution order,
    /// DDL preview, program object warnings, and production/readonly policy checks.
    pub async fn assess(&self, req: &MigrationAssessRequest) -> ZqlResult<MigrationAssessment> {
        if req.options.column_type_overrides.values().any(|value| {
            let ty = value.trim();
            let (name, args) = ty
                .split_once('(')
                .map_or((ty, None), |(name, args)| (name, Some(args)));
            name.trim().is_empty()
                || !name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ' ')
                || args.is_some_and(|s| {
                    !s.strip_suffix(')')
                        .is_some_and(|v| v.split(',').all(|n| n.trim().parse::<u32>().is_ok()))
                })
        }) {
            return Err(ZqlError::bad_request(
                MigrationMsg::InvalidTypeOverride.text(),
            ));
        }
        let (source_db_type, source_schema, mut source_details, program_warnings) =
            if let Some(conn_id) = req.source_connection_id {
                self.load_source_from_connection(conn_id, req.source_schema.as_deref(), &req.tables)
                    .await?
            } else if let Some(artifact_id) = req.source_artifact_id {
                self.load_source_from_artifact(artifact_id, &req.tables)
                    .await?
            } else {
                return Err(ZqlError::bad_request(
                    MigrationMsg::AssessSourceRequired.text(),
                ));
            };

        let mut policy_warnings = Vec::new();
        let (target_db_type, target_jdbc_url) =
            if let Some(target_conn_id) = req.target_connection_id {
                let target_conn = self.store.get_connection(target_conn_id)?;
                if target_conn.readonly {
                    policy_warnings.push(MigrationMsg::TargetReadonlyWarning.text().to_string());
                }
                if target_conn.environment == Environment::Prod
                    && ExecutionGuard::check_production(
                        &target_conn,
                        req.options.production_confirmation.as_deref(),
                    )
                    .is_err()
                {
                    policy_warnings.push(i18n::format_target_prod_warning(&target_conn.name));
                }
                (target_conn.db_type, target_conn.jdbc_url)
            } else if let Some(dt) = req.target_db_type {
                (dt, String::new())
            } else {
                (source_db_type, String::new())
            };

        // Compute topological FK dependency order
        let nodes: Vec<ExportOrderNode> = source_details
            .iter()
            .map(|d| ExportOrderNode {
                key: d.name.to_ascii_lowercase(),
                kind: "TABLE".to_string(),
                name: d.name.clone(),
            })
            .collect();
        let mut edges = Vec::new();
        for d in &source_details {
            let dependent = d.name.to_ascii_lowercase();
            for fk in &d.foreign_keys {
                let dependency = fk.referenced_table.to_ascii_lowercase();
                if dependent != dependency {
                    edges.push(ExportOrderEdge {
                        dependent: dependent.clone(),
                        dependency,
                    });
                }
            }
        }
        let order_res = order_schema_export(&nodes, &edges);
        let ordered_names: Vec<String> = order_res.ordered.iter().map(|n| n.name.clone()).collect();
        let cyclic_tables: Vec<String> = order_res.cycles.into_iter().flatten().collect();
        let order_index: HashMap<String, usize> = ordered_names
            .iter()
            .enumerate()
            .map(|(i, n)| (n.clone(), i))
            .collect();
        source_details.sort_by_key(|d| order_index.get(&d.name).copied().unwrap_or(usize::MAX));

        let mut table_assessments = Vec::with_capacity(source_details.len());
        for detail in &source_details {
            table_assessments.push(build_table_assessment(
                detail,
                source_db_type,
                target_db_type,
                &target_jdbc_url,
                req.target_schema.as_deref(),
                &req.options,
                &self.dialects,
            ));
        }

        if let (Some(src), Some(dst)) = (req.source_connection_id, req.target_connection_id) {
            self.reject_overlapping_tables(
                &self.store.get_connection(src)?,
                req.source_schema.as_deref(),
                &self.store.get_connection(dst)?,
                req.target_schema.as_deref(),
                &table_assessments,
            )
            .await?;
        }
        let has_blocking_issues = table_assessments
            .iter()
            .any(|t| !t.blocking_issues.is_empty());
        let ready =
            policy_warnings.is_empty() && !has_blocking_issues && !table_assessments.is_empty();
        Ok(MigrationAssessment {
            source_db_type,
            target_db_type,
            source_schema,
            target_schema: req.target_schema.clone(),
            execution_order: ordered_names,
            cyclic_tables,
            tables: table_assessments,
            program_object_warnings: program_warnings,
            policy_warnings,
            ready,
        })
    }

    /// Execute a Direct online migration from source connection to target connection.
    pub async fn start_direct_migration(
        &self,
        req: DirectMigrationRequest,
    ) -> ZqlResult<MigrationRunSummary> {
        self.start_direct_migration_run(req, None).await
    }

    async fn start_direct_migration_run(
        &self,
        req: DirectMigrationRequest,
        accepted: Option<tokio::sync::oneshot::Sender<MigrationJobRecord>>,
    ) -> ZqlResult<MigrationRunSummary> {
        let target_conn = self.store.get_connection(req.target_connection_id)?;
        enforce_target_write_policy(&target_conn, &req.options)?;
        let source_conn = self.store.get_connection(req.source_connection_id)?;
        // 旧版单字段仅在没有生产目标时可表示源连接确认。
        let source_confirmation = req.options.source_production_confirmation.as_deref().or(req
            .options
            .production_confirmation
            .as_deref()
            .filter(|_| target_conn.environment != Environment::Prod));
        ExecutionGuard::check_production(&source_conn, source_confirmation)?;

        let assessment = self
            .assess(&MigrationAssessRequest {
                source_connection_id: Some(req.source_connection_id),
                source_artifact_id: None,
                source_schema: req.source_schema.clone(),
                target_connection_id: Some(req.target_connection_id),
                target_db_type: Some(target_conn.db_type),
                target_schema: req.target_schema.clone(),
                tables: req.tables.clone(),
                options: req.options.clone(),
            })
            .await?;

        if assessment.tables.is_empty() {
            return Err(ZqlError::bad_request(
                MigrationMsg::NoMigratableTables.text(),
            ));
        }
        let blocking: Vec<String> = assessment
            .tables
            .iter()
            .flat_map(|t| t.blocking_issues.iter().cloned())
            .collect();
        if !blocking.is_empty() {
            return Err(ZqlError::bad_request(blocking.join("; ")));
        }

        let now = Utc::now().to_rfc3339();
        let job = self.store.insert_migration_job(&MigrationJobRecord {
            id: 0,
            mode: "DIRECT".to_string(),
            source_kind: "CONNECTION".to_string(),
            source_connection_id: Some(req.source_connection_id),
            source_artifact_id: None,
            source_db_type: source_conn.db_type.code().to_string(),
            source_schema: req.source_schema.clone(),
            target_connection_id: Some(req.target_connection_id),
            target_db_type: target_conn.db_type.code().to_string(),
            target_schema: req.target_schema.clone(),
            output_artifact_id: None,
            conflict_mode: req.conflict_mode.as_str().to_string(),
            options_json: serde_json::to_string(&req.options).unwrap_or_else(|_| "{}".to_string()),
            assessment_json: serde_json::to_string(&assessment).ok(),
            snapshot_token: None,
            status: "RUNNING".to_string(),
            phase: Some("DDL".to_string()),
            total_items: assessment.tables.len() as i64,
            completed_items: 0,
            failed_items: 0,
            total_rows: 0,
            migrated_rows: 0,
            migrated_bytes: 0,
            verify_status: None,
            verify_report_json: None,
            actor: req.actor.clone(),
            started_at: Some(now.clone()),
            finished_at: None,
            created_at: now,
        })?;
        let mut running = submit::RunningJob::new(&self.store, job.id);

        let mut items = Vec::with_capacity(assessment.tables.len());
        for (idx, tbl) in assessment.tables.iter().enumerate() {
            let item = self.store.insert_migration_item(&MigrationItemRecord {
                id: 0,
                job_id: job.id,
                item_kind: "TABLE".to_string(),
                source_name: tbl.source_name.clone(),
                target_name: tbl.target_name.clone(),
                table_id: Some(format!("t_{:04}", idx + 1)),
                execution_order: idx as i64,
                status: "PENDING".to_string(),
                source_rows: tbl.estimated_rows.unwrap_or(0),
                migrated_rows: 0,
                migrated_bytes: 0,
                total_parts: 0,
                completed_parts: 0,
                checkpoint_json: None,
                ddl_json: serde_json::to_string(&tbl.target_create_ddl).ok(),
                warnings_json: if tbl.warnings.is_empty() {
                    None
                } else {
                    serde_json::to_string(&tbl.warnings).ok()
                },
                verify_status: None,
                verify_detail_json: None,
                error_message: None,
                started_at: None,
                finished_at: None,
            })?;
            items.push(item);
        }

        let op_key = format!("migration-job-{}", job.id);
        let op_guard = self
            .coordinator
            .register_guarded_for_connections(
                op_key.clone(),
                OperationKind::Migration,
                Some(req.target_connection_id),
                &[req.source_connection_id],
                i18n::format_direct_job_title(job.id),
                assessment.tables.len() as u64,
            )
            .await?;
        let cancel = op_guard.cancel_token();
        running.cancel = Some(cancel.clone());
        if let Some(tx) = accepted {
            let _ = tx.send(job.clone());
        }

        // Load full source table details for column types
        let (_, _, source_details, _) = self
            .load_source_from_connection(
                req.source_connection_id,
                req.source_schema.as_deref(),
                &req.tables,
            )
            .await?;
        let detail_map: HashMap<String, ObjectDetail> = source_details
            .into_iter()
            .map(|d| (d.name.clone(), d))
            .collect();

        self.engine.pools.ensure_current(&source_conn)?;
        self.engine.pools.ensure_current(&target_conn)?;
        // Phase 1: Execute DDL sequentially in topological dependency order
        let mut executable_items = Vec::new();
        for (item, tbl) in items.iter().zip(assessment.tables.iter()) {
            if cancel.is_cancelled() {
                self.update_item_failed(item.id, MigrationMsg::TaskCancelled.text())?;
                continue;
            }
            match self
                .prepare_target_table(
                    &target_conn,
                    req.target_schema.as_deref(),
                    tbl,
                    req.conflict_mode,
                    &req.options,
                )
                .await
            {
                Ok(TablePrepOutcome::Proceed { index_warnings }) => {
                    if !index_warnings.is_empty() {
                        self.append_item_warnings(item.id, &index_warnings)?;
                    }
                    executable_items.push((item.clone(), tbl.clone()));
                }
                Ok(TablePrepOutcome::Skipped) => {
                    self.update_item_status(item.id, "SKIPPED", 0, 0, None)?;
                }
                Err(err) => {
                    self.update_item_failed(item.id, &err.message)?;
                }
            }
        }

        // Phase 2: Concurrent multi-table data copy (default 4, max 8; serialized for single-writer SQLite)
        self.update_job_phase(job.id, "DATA")?;
        let concurrency = if target_conn.db_type == DbType::Sqlite {
            1
        } else {
            req.options.effective_concurrency()
        };
        let source_schema = req.source_schema.clone();
        let target_schema = req.target_schema.clone();
        let options = req.options.clone();

        let _results: Vec<()> = stream::iter(executable_items)
            .map(|(item, tbl)| {
                let engine = Arc::clone(&self.engine);
                let dialects = Arc::clone(&self.dialects);
                let store = self.store.clone();
                let detail = detail_map.get(&tbl.source_name).cloned();
                let source_schema = source_schema.clone();
                let source_conn = &source_conn;
                let target_schema = target_schema.clone();
                let target_conn = &target_conn;
                let options = options.clone();
                let cancel = cancel.clone();
                async move {
                    if cancel.is_cancelled() {
                        let _ = update_item_failed_in_store(
                            &store,
                            item.id,
                            MigrationMsg::TaskCancelled.text(),
                        );
                        return;
                    }
                    let _ = update_item_running_in_store(&store, item.id);
                    let res = copy_table_direct(
                        &engine,
                        &dialects,
                        source_conn,
                        source_schema.as_deref(),
                        target_conn,
                        target_schema.as_deref(),
                        &tbl,
                        detail.as_ref(),
                        &options,
                        &cancel,
                    )
                    .await;
                    match res {
                        Ok((rows, bytes)) => {
                            let _ = update_item_status_in_store(
                                &store,
                                item.id,
                                "COMPLETED",
                                rows as i64,
                                bytes as i64,
                                None,
                            );
                        }
                        Err(err) => {
                            let _ = update_item_failed_in_store(&store, item.id, &err.message);
                        }
                    }
                }
            })
            .buffer_unordered(concurrency)
            .collect()
            .await;

        let verification = self
            .verify_before_finish(job.id, req.options.verification_level, &op_guard)
            .await?;
        self.finalize_job_counts(job.id, cancel.is_cancelled())?;
        op_guard.finish();

        let final_job = self.get_job(job.id)?;
        let final_items = self.list_job_items(job.id)?;

        let _ = self.store.append_audit_log(&NewAuditEvent {
            connection_id: Some(req.target_connection_id),
            actor: req.actor,
            action: "MIGRATION_DIRECT".to_string(),
            target: Some(format!(
                "job#{} {} -> {}",
                final_job.id, source_conn.name, target_conn.name
            )),
            detail: Some(format!(
                "status={}, tables={}, rows={}",
                final_job.status, final_job.total_items, final_job.migrated_rows
            )),
            remote_address: None,
            forwarded_for: None,
            user_agent: None,
            request_id: None,
        });

        Ok(MigrationRunSummary {
            job: final_job,
            items: final_items,
            artifact: None,
            verification,
        })
    }

    /// Export source connection tables into a `.zqlpkg` v1 archive and register it in `zql-store`.
    pub async fn export_to_artifact(
        &self,
        req: ExportArtifactRequest,
    ) -> ZqlResult<MigrationRunSummary> {
        self.export_to_artifact_run(req, None).await
    }

    async fn export_to_artifact_run(
        &self,
        req: ExportArtifactRequest,
        accepted: Option<tokio::sync::oneshot::Sender<MigrationJobRecord>>,
    ) -> ZqlResult<MigrationRunSummary> {
        let source_conn = self.store.get_connection(req.source_connection_id)?;
        ExecutionGuard::check_production(
            &source_conn,
            req.options
                .source_production_confirmation
                .as_deref()
                .or(req.options.production_confirmation.as_deref()),
        )?;
        let (source_db_type, source_schema, source_details, _) = self
            .load_source_from_connection(
                req.source_connection_id,
                req.source_schema.as_deref(),
                &req.tables,
            )
            .await?;

        if source_details.is_empty() {
            return Err(ZqlError::bad_request(
                MigrationMsg::NoExportableTables.text(),
            ));
        }

        let migrations_dir = self.store.home().migrations_dir();
        std::fs::create_dir_all(&migrations_dir).map_err(io_err)?;
        let ts = Utc::now().format("%Y%m%d_%H%M%S");
        let base_name = req
            .artifact_name
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(sanitize_filename)
            .unwrap_or_else(|| format!("{}_{ts}", sanitize_filename(&source_conn.name)));
        let file_name = if base_name.ends_with(".zqlpkg") {
            base_name
        } else {
            format!("{base_name}.zqlpkg")
        };
        let artifact_path = migrations_dir.join(format!("{}.zqlpkg", uuid::Uuid::new_v4()));
        let mut cleanup = artifacts::TempPackage::new(artifact_path.clone());

        let now = Utc::now().to_rfc3339();
        let job = self.store.insert_migration_job(&MigrationJobRecord {
            id: 0,
            mode: "EXPORT_ARTIFACT".to_string(),
            source_kind: "CONNECTION".to_string(),
            source_connection_id: Some(req.source_connection_id),
            source_artifact_id: None,
            source_db_type: source_db_type.code().to_string(),
            source_schema: source_schema.clone(),
            target_connection_id: None,
            target_db_type: "ARTIFACT".to_string(),
            target_schema: None,
            output_artifact_id: None,
            conflict_mode: "SKIP".to_string(),
            options_json: serde_json::to_string(&req.options).unwrap_or_else(|_| "{}".to_string()),
            assessment_json: None,
            snapshot_token: None,
            status: "RUNNING".to_string(),
            phase: Some("EXPORT".to_string()),
            total_items: source_details.len() as i64,
            completed_items: 0,
            failed_items: 0,
            total_rows: 0,
            migrated_rows: 0,
            migrated_bytes: 0,
            verify_status: None,
            verify_report_json: None,
            actor: req.actor.clone(),
            started_at: Some(now.clone()),
            finished_at: None,
            created_at: now,
        })?;
        let mut running = submit::RunningJob::new(&self.store, job.id);

        let op_key = format!("migration-export-{}", job.id);
        let op_guard = self
            .coordinator
            .register_guarded(
                op_key.clone(),
                OperationKind::Migration,
                Some(req.source_connection_id),
                i18n::format_export_job_title(&file_name),
                source_details.len() as u64,
            )
            .await?;
        let cancel = op_guard.cancel_token();
        running.cancel = Some(cancel.clone());
        if let Some(tx) = accepted {
            let _ = tx.send(job.clone());
        }

        let mut writer =
            ZqlPackageWriter::create(&artifact_path, source_db_type, None, source_schema.clone())?;
        writer.write_schema(&PackageSchema {
            source_db_type,
            source_schema: source_schema.clone(),
            tables: source_details.clone(),
        })?;

        let source_dialect = self
            .dialects
            .dialect_for(source_db_type, &source_conn.jdbc_url);
        let mut items = Vec::with_capacity(source_details.len());

        for (idx, detail) in source_details.iter().enumerate() {
            let table_id = format!("t_{:04}", idx + 1);
            let item = self.store.insert_migration_item(&MigrationItemRecord {
                id: 0,
                job_id: job.id,
                item_kind: "TABLE".to_string(),
                source_name: detail.name.clone(),
                target_name: detail.name.clone(),
                table_id: Some(table_id.clone()),
                execution_order: idx as i64,
                status: "RUNNING".to_string(),
                source_rows: 0,
                migrated_rows: 0,
                migrated_bytes: 0,
                total_parts: 0,
                completed_parts: 0,
                checkpoint_json: None,
                ddl_json: None,
                warnings_json: None,
                verify_status: None,
                verify_detail_json: None,
                error_message: None,
                started_at: Some(Utc::now().to_rfc3339()),
                finished_at: None,
            })?;

            if cancel.is_cancelled() {
                self.update_item_failed(item.id, MigrationMsg::ExportCancelled.text())?;
                items.push(item);
                continue;
            }

            let qualified = qualify_table_name(
                source_dialect.as_ref(),
                detail.schema_name.as_deref().or(source_schema.as_deref()),
                &detail.name,
            );
            let base_sql =
                build_ordered_select_sql(source_dialect.as_ref(), &qualified, Some(detail));
            let col_names: Vec<String> = detail.columns.iter().map(|c| c.name.clone()).collect();
            let col_hints: Vec<Option<&ColumnInfo>> = detail.columns.iter().map(Some).collect();

            let pooled = self.engine.pools.borrow(req.source_connection_id).await?;
            self.engine.pools.ensure_current(&source_conn)?;
            let mut tbl_stream = writer.begin_table_stream(
                &table_id,
                detail.schema_name.clone().or_else(|| source_schema.clone()),
                &detail.name,
                col_names,
                package::MAX_PART_ROWS,
                package::MAX_PART_BYTES,
            )?;

            let table_err: Option<ZqlError> = if pooled.session().supports_streaming_batches() {
                let read_cancel = cancel.child_token();
                let (batch_tx, batch_rx) = tokio::sync::mpsc::channel::<QueryBatch>(4);
                let query_fut = pooled.session().query_batches(
                    &base_sql,
                    &[],
                    0,
                    MIGRATION_STREAM_BATCH_SIZE,
                    3600,
                    read_cancel.clone(),
                    batch_tx,
                );
                let write_fut = async {
                    let mut rx = batch_rx;
                    let res: ZqlResult<()> = async {
                        let mut cells_buf: Vec<ZqlbCell> = Vec::with_capacity(col_hints.len());
                        while let Some(batch) = rx.recv().await {
                            if cancel.is_cancelled() {
                                return Err(ZqlError::new(
                                    409,
                                    ErrorCode::SqlCancelled,
                                    MigrationMsg::ExportCancelled.text(),
                                ));
                            }
                            for (row_idx, r) in batch.rows.iter().enumerate() {
                                cells_buf.clear();
                                for (ci, v) in r.iter().enumerate() {
                                    cells_buf.push(ZqlbCell::from_cell_value_typed(
                                        v,
                                        col_hints.get(ci).copied().flatten(),
                                        batch.is_binary_cell(row_idx, ci),
                                    ));
                                }
                                tbl_stream.write_row(&cells_buf)?;
                            }
                            tokio::task::yield_now().await;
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
                let (query_res, write_res) = tokio::join!(query_fut, write_fut);
                match (write_res, query_res) {
                    (Err(err), _) => Some(err),
                    (Ok(()), Err(err)) => Some(err),
                    (Ok(()), Ok(_)) if cancel.is_cancelled() => Some(ZqlError::new(
                        409,
                        ErrorCode::SqlCancelled,
                        MigrationMsg::ExportCancelled.text(),
                    )),
                    (Ok(()), Ok(_)) => None,
                }
            } else {
                let keyset_pk = single_stable_pk_column(Some(detail));
                let mut last_pk: Option<CellValue> = None;
                let mut offset = 0usize;
                let mut cells_buf: Vec<ZqlbCell> = Vec::with_capacity(col_hints.len());
                let mut err_out: Option<ZqlError> = None;

                loop {
                    if cancel.is_cancelled() {
                        err_out = Some(ZqlError::new(
                            409,
                            ErrorCode::SqlCancelled,
                            MigrationMsg::ExportCancelled.text(),
                        ));
                        break;
                    }
                    let (paged_sql, used_keyset) = match keyset_pk {
                        Some((_, pk_col)) => match build_keyset_page_query(
                            source_dialect.as_ref(),
                            &qualified,
                            pk_col,
                            last_pk.as_ref(),
                            MIGRATION_READ_CHUNK_SIZE,
                        ) {
                            Some(q) => (q, true),
                            None => (
                                source_dialect.page_query(
                                    &base_sql,
                                    MIGRATION_READ_CHUNK_SIZE,
                                    offset,
                                ),
                                false,
                            ),
                        },
                        None => (
                            source_dialect.page_query(&base_sql, MIGRATION_READ_CHUNK_SIZE, offset),
                            false,
                        ),
                    };
                    match pooled
                        .session()
                        .execute_query(
                            &paged_sql,
                            &[],
                            MIGRATION_READ_CHUNK_SIZE,
                            300,
                            cancel.clone(),
                        )
                        .await
                    {
                        Ok(mut qr) => {
                            if !used_keyset {
                                crate::strip_pagination_helper_column(
                                    &mut qr,
                                    source_dialect.as_ref(),
                                );
                            }
                            let page_len = qr.rows.len();
                            for (row_idx, r) in qr.rows.iter().enumerate() {
                                cells_buf.clear();
                                for (ci, v) in r.iter().enumerate() {
                                    cells_buf.push(ZqlbCell::from_cell_value_typed(
                                        v,
                                        col_hints.get(ci).copied().flatten(),
                                        qr.is_binary_cell(row_idx, ci),
                                    ));
                                }
                                if let Err(err) = tbl_stream.write_row(&cells_buf) {
                                    err_out = Some(err);
                                    break;
                                }
                            }
                            if err_out.is_some() || page_len < MIGRATION_READ_CHUNK_SIZE {
                                break;
                            }
                            offset += page_len;
                            if used_keyset
                                && let Some((pk_idx, _)) = keyset_pk
                                && let Some(last_row) = qr.rows.last()
                                && let Some(pk_val) = last_row.get(pk_idx)
                                && !matches!(pk_val, CellValue::Null)
                            {
                                last_pk = Some(pk_val.clone());
                            } else if used_keyset {
                                last_pk = None;
                            }
                        }
                        Err(err) => {
                            err_out = Some(err);
                            break;
                        }
                    }
                }
                err_out
            };

            if let Some(err) = table_err {
                self.update_item_failed(item.id, &err.message)?;
                self.finalize_job_counts(job.id, cancel.is_cancelled())?;
                return Err(if cancel.is_cancelled() {
                    ZqlError::new(
                        409,
                        ErrorCode::SqlCancelled,
                        MigrationMsg::ExportCancelledSentence.text(),
                    )
                } else {
                    ZqlError::new(
                        err.status,
                        err.code,
                        i18n::format_export_incomplete_failed(&err.message),
                    )
                });
            } else {
                let meta = tbl_stream.finish()?;
                self.update_item_status(
                    item.id,
                    "COMPLETED",
                    meta.row_count as i64,
                    meta.data_bytes as i64,
                    Some(meta.part_count as i32),
                )?;
            }
            items.push(item);
        }

        if cancel.is_cancelled() {
            self.finalize_job_counts(job.id, true)?;
            return Err(ZqlError::new(
                409,
                ErrorCode::SqlCancelled,
                MigrationMsg::ExportCancelledSentence.text(),
            ));
        }
        let manifest: PackageManifest = writer.finish()?;
        let (checksum, file_size) = artifacts::file_digest(&artifact_path)?;

        // Optional remote storage upload (use flat filename compatible with Local/Mount/SFTP/FTP adapters)
        let mut uploaded_remote_path = req
            .remote_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        if let Some(profile_id) = req.storage_profile_id {
            let profile = self.store.get_storage_profile(profile_id)?;
            let secrets = self.store.get_storage_profile_secrets(profile_id)?;
            let adapter = BackupStorageRegistry::for_profile(profile, secrets)?;
            let remote_rel = match req
                .remote_path
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(custom) => {
                    crate::storage::validate_remote_file_name(custom)?;
                    custom.to_string()
                }
                None => file_name.clone(),
            };
            let stored = adapter.upload_atomic(&artifact_path, &remote_rel).await?;
            uploaded_remote_path = Some(stored);
        }

        let artifact = self
            .store
            .insert_migration_artifact(&MigrationArtifactRecord {
                id: 0,
                name: file_name.clone(),
                file_path: artifact_path.to_string_lossy().to_string(),
                storage_profile_id: req.storage_profile_id,
                remote_path: uploaded_remote_path,
                file_size,
                checksum,
                source_db_type: source_db_type.code().to_string(),
                source_version: None,
                source_schema: source_schema.clone(),
                format_version: i32::from(ZQLB_FORMAT_VERSION),
                table_count: manifest.table_count as i64,
                total_rows: manifest.total_rows as i64,
                total_bytes: manifest.total_bytes as i64,
                manifest_json: serde_json::to_string(&manifest)
                    .unwrap_or_else(|_| "{}".to_string()),
                owner_user_id: None,
                created_at: Utc::now().to_rfc3339(),
                expires_at: None,
            })?;

        cleanup.keep();
        self.store.with_conn(|conn| {
            conn.execute(
                "UPDATE migration_job SET output_artifact_id = ?1 WHERE id = ?2",
                params![artifact.id, job.id],
            )
            .map_err(sqlite_err)?;
            Ok(())
        })?;

        self.finalize_job_counts(job.id, cancel.is_cancelled())?;
        op_guard.finish();
        let final_job = self.get_job(job.id)?;
        let final_items = self.list_job_items(job.id)?;

        let _ = self.store.append_audit_log(&NewAuditEvent {
            connection_id: Some(req.source_connection_id),
            actor: req.actor,
            action: "MIGRATION_EXPORT_ARTIFACT".to_string(),
            target: Some(format!("artifact#{} {}", artifact.id, artifact.name)),
            detail: Some(format!(
                "status={}, tables={}, rows={}",
                final_job.status, artifact.table_count, artifact.total_rows
            )),
            remote_address: None,
            forwarded_for: None,
            user_agent: None,
            request_id: None,
        });

        Ok(MigrationRunSummary {
            job: final_job,
            items: final_items,
            artifact: Some(artifact),
            verification: None,
        })
    }

    /// Import a `.zqlpkg` v1 archive into a target connection.
    pub async fn import_from_artifact(
        &self,
        req: ImportArtifactRequest,
    ) -> ZqlResult<MigrationRunSummary> {
        self.import_from_artifact_run(req, None).await
    }

    async fn import_from_artifact_run(
        &self,
        req: ImportArtifactRequest,
        accepted: Option<tokio::sync::oneshot::Sender<MigrationJobRecord>>,
    ) -> ZqlResult<MigrationRunSummary> {
        let artifact = self.get_artifact(req.artifact_id)?;
        let target_conn = self.store.get_connection(req.target_connection_id)?;
        enforce_target_write_policy(&target_conn, &req.options)?;

        // Verify manifest/schema metadata up front in O(1); every `.zqlb` part SHA-256 is
        // verified in a single streaming pass during `import_table_from_artifact` (and outer
        // archive digest is verified by `load_source_from_artifact` via `artifacts::check_digest`).
        let artifact_path = PathBuf::from(&artifact.file_path);
        let locale = zql_core::i18n::current_locale();
        let reader = tokio::task::spawn_blocking(move || -> ZqlResult<ZqlPackageReader> {
            zql_core::i18n::with_locale(locale, || {
                let mut reader = ZqlPackageReader::open(&artifact_path)?;
                reader.verify_metadata_and_schema()?;
                Ok(reader)
            })
        })
        .await
        .map_err(|e| ZqlError::internal(format!("Migration package verify task failed: {e}")))??;

        let assessment = self
            .assess(&MigrationAssessRequest {
                source_connection_id: None,
                source_artifact_id: Some(req.artifact_id),
                source_schema: artifact.source_schema.clone(),
                target_connection_id: Some(req.target_connection_id),
                target_db_type: Some(target_conn.db_type),
                target_schema: req.target_schema.clone(),
                tables: req.tables.clone(),
                options: req.options.clone(),
            })
            .await?;

        if assessment.tables.is_empty() {
            return Err(ZqlError::bad_request(
                MigrationMsg::NoImportableTables.text(),
            ));
        }
        let blocking: Vec<String> = assessment
            .tables
            .iter()
            .flat_map(|t| t.blocking_issues.iter().cloned())
            .collect();
        if !blocking.is_empty() {
            return Err(ZqlError::bad_request(blocking.join("; ")));
        }

        let now = Utc::now().to_rfc3339();
        let job = self.store.insert_migration_job(&MigrationJobRecord {
            id: 0,
            mode: "IMPORT_ARTIFACT".to_string(),
            source_kind: "ARTIFACT".to_string(),
            source_connection_id: None,
            source_artifact_id: Some(req.artifact_id),
            source_db_type: artifact.source_db_type.clone(),
            source_schema: artifact.source_schema.clone(),
            target_connection_id: Some(req.target_connection_id),
            target_db_type: target_conn.db_type.code().to_string(),
            target_schema: req.target_schema.clone(),
            output_artifact_id: None,
            conflict_mode: req.conflict_mode.as_str().to_string(),
            options_json: serde_json::to_string(&req.options).unwrap_or_else(|_| "{}".to_string()),
            assessment_json: serde_json::to_string(&assessment).ok(),
            snapshot_token: None,
            status: "RUNNING".to_string(),
            phase: Some("DDL".to_string()),
            total_items: assessment.tables.len() as i64,
            completed_items: 0,
            failed_items: 0,
            total_rows: 0,
            migrated_rows: 0,
            migrated_bytes: 0,
            verify_status: None,
            verify_report_json: None,
            actor: req.actor.clone(),
            started_at: Some(now.clone()),
            finished_at: None,
            created_at: now,
        })?;
        let mut running = submit::RunningJob::new(&self.store, job.id);

        let table_meta_by_name: HashMap<String, package::PackageTableMeta> = reader
            .manifest
            .tables
            .iter()
            .map(|t| (t.name.clone(), t.clone()))
            .collect();

        let mut items = Vec::with_capacity(assessment.tables.len());
        for (idx, tbl) in assessment.tables.iter().enumerate() {
            let meta = table_meta_by_name.get(&tbl.source_name);
            let item = self.store.insert_migration_item(&MigrationItemRecord {
                id: 0,
                job_id: job.id,
                item_kind: "TABLE".to_string(),
                source_name: tbl.source_name.clone(),
                target_name: tbl.target_name.clone(),
                table_id: meta.map(|m| m.table_id.clone()),
                execution_order: idx as i64,
                status: "PENDING".to_string(),
                source_rows: meta.map(|m| m.row_count as i64).unwrap_or(0),
                migrated_rows: 0,
                migrated_bytes: 0,
                total_parts: meta.map(|m| m.part_count as i64).unwrap_or(0),
                completed_parts: 0,
                checkpoint_json: None,
                ddl_json: serde_json::to_string(&tbl.target_create_ddl).ok(),
                warnings_json: if tbl.warnings.is_empty() {
                    None
                } else {
                    serde_json::to_string(&tbl.warnings).ok()
                },
                verify_status: None,
                verify_detail_json: None,
                error_message: None,
                started_at: None,
                finished_at: None,
            })?;
            items.push(item);
        }

        let op_key = format!("migration-import-{}", job.id);
        let op_guard = self
            .coordinator
            .register_guarded(
                op_key.clone(),
                OperationKind::Migration,
                Some(req.target_connection_id),
                i18n::format_import_job_title(&artifact.name, &target_conn.name),
                assessment.tables.len() as u64,
            )
            .await?;
        let cancel = op_guard.cancel_token();
        running.cancel = Some(cancel.clone());
        if let Some(tx) = accepted {
            let _ = tx.send(job.clone());
        }

        // Phase 1: DDL sequentially in topological order
        let mut work_items = Vec::new();
        for (item, tbl) in items.iter().zip(assessment.tables.iter()) {
            if cancel.is_cancelled() {
                self.update_item_failed(item.id, MigrationMsg::TaskCancelled.text())?;
                continue;
            }
            match self
                .prepare_target_table(
                    &target_conn,
                    req.target_schema.as_deref(),
                    tbl,
                    req.conflict_mode,
                    &req.options,
                )
                .await
            {
                Ok(TablePrepOutcome::Proceed { index_warnings }) => {
                    if !index_warnings.is_empty() {
                        self.append_item_warnings(item.id, &index_warnings)?;
                    }
                    work_items.push((item.clone(), tbl.clone()));
                }
                Ok(TablePrepOutcome::Skipped) => {
                    self.update_item_status(item.id, "SKIPPED", 0, 0, None)?;
                }
                Err(err) => {
                    self.update_item_failed(item.id, &err.message)?;
                }
            }
        }

        // Phase 2: Concurrent multi-table import (serialized for single-writer SQLite)
        self.update_job_phase(job.id, "DATA")?;
        let concurrency = if target_conn.db_type == DbType::Sqlite {
            1
        } else {
            req.options.effective_concurrency()
        };
        let artifact_path = PathBuf::from(&artifact.file_path);
        let target_schema = req.target_schema.clone();
        let options = req.options.clone();

        let _results: Vec<()> = stream::iter(work_items)
            .map(|(item, tbl)| {
                let engine = Arc::clone(&self.engine);
                let dialects = Arc::clone(&self.dialects);
                let store = self.store.clone();
                let artifact_path = artifact_path.clone();
                let target_schema = target_schema.clone();
                let target_conn = &target_conn;
                let options = options.clone();
                let cancel = cancel.clone();
                async move {
                    if cancel.is_cancelled() {
                        let _ = update_item_failed_in_store(
                            &store,
                            item.id,
                            MigrationMsg::TaskCancelled.text(),
                        );
                        return;
                    }
                    let _ = update_item_running_in_store(&store, item.id);
                    let res = import_table_from_artifact(
                        &engine,
                        &dialects,
                        &artifact_path,
                        item.table_id.as_deref().unwrap_or(""),
                        target_conn,
                        target_schema.as_deref(),
                        &tbl,
                        &options,
                        &cancel,
                    )
                    .await;
                    match res {
                        Ok((rows, bytes, parts)) => {
                            let _ = update_item_status_in_store(
                                &store,
                                item.id,
                                "COMPLETED",
                                rows as i64,
                                bytes as i64,
                                Some(parts),
                            );
                        }
                        Err(err) => {
                            let _ = update_item_failed_in_store(&store, item.id, &err.message);
                        }
                    }
                }
            })
            .buffer_unordered(concurrency)
            .collect()
            .await;

        let verification = self
            .verify_before_finish(job.id, req.options.verification_level, &op_guard)
            .await?;
        self.finalize_job_counts(job.id, cancel.is_cancelled())?;
        op_guard.finish();

        let final_job = self.get_job(job.id)?;
        let final_items = self.list_job_items(job.id)?;

        let _ = self.store.append_audit_log(&NewAuditEvent {
            connection_id: Some(req.target_connection_id),
            actor: req.actor,
            action: "MIGRATION_IMPORT_ARTIFACT".to_string(),
            target: Some(format!(
                "job#{} artifact#{} -> {}",
                final_job.id, artifact.id, target_conn.name
            )),
            detail: Some(format!(
                "status={}, rows={}",
                final_job.status, final_job.migrated_rows
            )),
            remote_address: None,
            forwarded_for: None,
            user_agent: None,
            request_id: None,
        });

        Ok(MigrationRunSummary {
            job: final_job,
            items: final_items,
            artifact: Some(artifact),
            verification,
        })
    }

    /// Retry only the failed items of an existing migration job (resumable checkpoints).
    pub async fn retry_failed(&self, job_id: i64, actor: &str) -> ZqlResult<MigrationRunSummary> {
        self.retry_confirmed(job_id, actor, None).await
    }

    pub async fn retry_confirmed(
        &self,
        job_id: i64,
        actor: &str,
        confirmation: Option<String>,
    ) -> ZqlResult<MigrationRunSummary> {
        self.retry_with_confirmations(job_id, actor, None, confirmation)
            .await
    }

    pub async fn retry_with_confirmations(
        &self,
        job_id: i64,
        actor: &str,
        source_confirmation: Option<String>,
        confirmation: Option<String>,
    ) -> ZqlResult<MigrationRunSummary> {
        let job = self.get_job(job_id)?;
        let items = self.list_job_items(job_id)?;
        let failed_items: Vec<MigrationItemRecord> = items
            .into_iter()
            .filter(|i| i.status.eq_ignore_ascii_case("FAILED"))
            .collect();

        if failed_items.is_empty() {
            return Err(ZqlError::bad_request(i18n::format_retry_no_failed_items(
                job_id,
            )));
        }

        let target_conn_id = job
            .target_connection_id
            .ok_or_else(|| ZqlError::bad_request(MigrationMsg::RetryRequiresTarget.text()))?;
        let target_conn = self.store.get_connection(target_conn_id)?;
        let mut options: MigrationOptions = serde_json::from_str(&job.options_json)
            .map_err(|_| ZqlError::bad_request(MigrationMsg::InvalidJobOptions.text()))?;
        options.production_confirmation = confirmation;
        enforce_target_write_policy(&target_conn, &options)?;

        let assessment: MigrationAssessment = job
            .assessment_json
            .as_deref()
            .and_then(|s| serde_json::from_str(s).ok())
            .ok_or_else(|| ZqlError::bad_request(MigrationMsg::MissingAssessmentMetadata.text()))?;
        let retry_source = if job.source_kind == "ARTIFACT" {
            let id = job.source_artifact_id.ok_or_else(|| {
                ZqlError::bad_request(MigrationMsg::MissingSourceArtifactId.text())
            })?;
            self.load_source_from_artifact(id, &[]).await?;
            None
        } else {
            let id = job.source_connection_id.ok_or_else(|| {
                ZqlError::bad_request(MigrationMsg::MissingSourceConnectionId.text())
            })?;
            let source = self.store.get_connection(id)?;
            ExecutionGuard::check_production(&source, source_confirmation.as_deref())?;
            self.reject_overlapping_tables(
                &source,
                job.source_schema.as_deref(),
                &target_conn,
                job.target_schema.as_deref(),
                &assessment.tables,
            )
            .await?;
            Some(source)
        };
        let tbl_map: HashMap<String, TableAssessment> = assessment
            .tables
            .into_iter()
            .map(|t| (t.source_name.clone(), t))
            .collect();

        let conflict_mode: MigrationConflictMode =
            serde_json::from_value(serde_json::Value::String(job.conflict_mode.clone()))
                .map_err(|_| ZqlError::bad_request(MigrationMsg::InvalidConflictMode.text()))?;
        let extra_conns: Vec<i64> = retry_source.as_ref().map(|s| s.id).into_iter().collect();
        let guard = self
            .coordinator
            .register_guarded_for_connections(
                format!("migration-job-{job_id}"),
                OperationKind::Migration,
                Some(target_conn_id),
                &extra_conns,
                i18n::format_retry_job_title(job_id),
                failed_items.len() as u64,
            )
            .await?;
        let cancel = guard.cancel_token();
        self.store.with_conn(|conn| {
            conn.execute(
                "UPDATE migration_job SET status='RUNNING', phase='RETRY', finished_at=NULL,
                 verify_status=NULL, verify_report_json=NULL WHERE id=?1",
                params![job_id],
            )
            .map_err(sqlite_err)?;
            Ok(())
        })?;
        let mut running = submit::RunningJob::new(&self.store, job_id);
        running.cancel = Some(cancel.clone());

        // Pre-fetch real source table details for ordered pagination and column type hints (P2-11).
        let mut retry_source_details: HashMap<String, ObjectDetail> = HashMap::new();
        if let Some(src_conn) = retry_source.as_ref() {
            for item in &failed_items {
                if let Ok(detail) = self
                    .engine
                    .metadata
                    .object_detail(src_conn.id, job.source_schema.as_deref(), &item.source_name)
                    .await
                {
                    retry_source_details.insert(item.source_name.clone(), detail);
                }
            }
        }

        for item in &failed_items {
            if cancel.is_cancelled() {
                break;
            }
            let Some(tbl) = tbl_map.get(&item.source_name) else {
                continue;
            };
            match self
                .prepare_target_table(
                    &target_conn,
                    job.target_schema.as_deref(),
                    tbl,
                    conflict_mode,
                    &options,
                )
                .await
            {
                Ok(TablePrepOutcome::Proceed { index_warnings }) => {
                    if !index_warnings.is_empty() {
                        self.append_item_warnings(item.id, &index_warnings)?;
                    }
                }
                Ok(TablePrepOutcome::Skipped) => {
                    self.update_item_status(item.id, "SKIPPED", 0, 0, None)?;
                    continue;
                }
                Err(err) => {
                    self.update_item_failed(item.id, &err.message)?;
                    continue;
                }
            }

            update_item_running_in_store(&self.store, item.id)?;
            let res = if job.source_kind == "ARTIFACT" {
                let artifact_id = job.source_artifact_id.ok_or_else(|| {
                    ZqlError::bad_request(MigrationMsg::MissingSourceArtifactId.text())
                })?;
                let artifact = self.get_artifact(artifact_id)?;
                import_table_from_artifact(
                    &self.engine,
                    &self.dialects,
                    Path::new(&artifact.file_path),
                    item.table_id.as_deref().unwrap_or(""),
                    &target_conn,
                    job.target_schema.as_deref(),
                    tbl,
                    &options,
                    &cancel,
                )
                .await
                .map(|(r, b, _)| (r, b))
            } else {
                let src_conn = retry_source.as_ref().ok_or_else(|| {
                    ZqlError::bad_request(MigrationMsg::MissingSourceConnectionId.text())
                })?;
                let detail = retry_source_details.get(&item.source_name);
                copy_table_direct(
                    &self.engine,
                    &self.dialects,
                    src_conn,
                    job.source_schema.as_deref(),
                    &target_conn,
                    job.target_schema.as_deref(),
                    tbl,
                    detail,
                    &options,
                    &cancel,
                )
                .await
            };

            match res {
                Ok((rows, bytes)) => {
                    self.update_item_status(item.id, "COMPLETED", rows as i64, bytes as i64, None)?;
                }
                Err(err) => {
                    self.update_item_failed(item.id, &err.message)?;
                }
            }
        }

        // Re-run configured verification before finalizing retried migration job (P2-11).
        let verification = self
            .verify_before_finish(job_id, options.verification_level, &guard)
            .await?;
        self.finalize_job_counts(job_id, cancel.is_cancelled())?;
        guard.finish();
        let final_job = self.get_job(job_id)?;
        let final_items = self.list_job_items(job_id)?;
        let _ = self.store.append_audit_log(&NewAuditEvent {
            connection_id: Some(target_conn_id),
            actor: actor.to_string(),
            action: "MIGRATION_RETRY_FAILED".to_string(),
            target: Some(format!("job#{job_id}")),
            detail: Some(format!(
                "status={}, retried={}",
                final_job.status,
                failed_items.len()
            )),
            remote_address: None,
            forwarded_for: None,
            user_agent: None,
            request_id: None,
        });

        Ok(MigrationRunSummary {
            job: final_job,
            items: final_items,
            artifact: None,
            verification,
        })
    }

    /// Run L1 (count), L2 (sampled), or L3_FULL_HASH (order-independent full SHA-256 row digest)
    /// verification for a completed migration job.
    pub async fn verify_job(
        &self,
        job_id: i64,
        level: VerificationLevel,
    ) -> ZqlResult<MigrationVerificationReport> {
        let job = self.get_job(job_id)?;
        let extra_conns: Vec<i64> = job.source_connection_id.into_iter().collect();
        let guard = self
            .coordinator
            .register_guarded_for_connections(
                format!("migration-job-{job_id}"),
                OperationKind::Migration,
                job.target_connection_id,
                &extra_conns,
                i18n::format_verify_job_title(job_id),
                job.total_items as u64,
            )
            .await?;
        guard.update_progress(Some("VERIFY"), 0, None).await;
        self.verify_with_token(job_id, level, &guard.cancel_token())
            .await
    }

    async fn verify_before_finish(
        &self,
        job_id: i64,
        level: VerificationLevel,
        guard: &crate::OperationGuard,
    ) -> ZqlResult<Option<MigrationVerificationReport>> {
        let cancel = guard.cancel_token();
        if level == VerificationLevel::None || cancel.is_cancelled() {
            return Ok(None);
        }
        self.update_job_phase(job_id, "VERIFY")?;
        guard.update_progress(Some("VERIFY"), 0, None).await;
        match self.verify_with_token(job_id, level, &cancel).await {
            Ok(report) => Ok(Some(report)),
            Err(_) if cancel.is_cancelled() => Ok(None),
            Err(err) => Err(err),
        }
    }

    async fn verify_with_token(
        &self,
        job_id: i64,
        level: VerificationLevel,
        cancel: &CancellationToken,
    ) -> ZqlResult<MigrationVerificationReport> {
        let job = self.get_job(job_id)?;
        let items = self.list_job_items(job_id)?;
        let target_conn_id = job
            .target_connection_id
            .ok_or_else(|| ZqlError::bad_request(MigrationMsg::VerifyRequiresTarget.text()))?;
        let target_conn = self.store.get_connection(target_conn_id)?;
        let target_dialect = self
            .dialects
            .dialect_for(target_conn.db_type, &target_conn.jdbc_url);

        let artifact_path = if let Some(aid) = job.source_artifact_id {
            let art = self.get_artifact(aid)?;
            Some(PathBuf::from(art.file_path))
        } else {
            None
        };

        let source_conn = match job.source_connection_id {
            Some(cid) => Some(self.store.get_connection(cid)?),
            None => None,
        };

        let mut results = Vec::new();
        let mut all_passed = true;

        for item in &items {
            check_verification_cancelled(cancel)?;
            if item.status != "COMPLETED" {
                all_passed &= item.status == "SKIPPED";
                continue;
            }
            let target_qualified = qualify_table_name(
                target_dialect.as_ref(),
                job.target_schema.as_deref(),
                &item.target_name,
            );
            let (source_rows, source_digest) = if let Some(art_path) = artifact_path.as_ref() {
                let path_owned = art_path.clone();
                let tid = item.table_id.clone().unwrap_or_default();
                let cancel_bg = cancel.clone();
                let locale = zql_core::i18n::current_locale();
                tokio::task::spawn_blocking(move || -> ZqlResult<(u64, Option<String>)> {
                    zql_core::i18n::with_locale(locale, || {
                        let mut reader = ZqlPackageReader::open(&path_owned)?;
                        let paths: Vec<String> = reader
                            .manifest
                            .parts
                            .iter()
                            .filter(|part| part.table_id == tid)
                            .map(|part| part.path.clone())
                            .collect();
                        let mut acc = RowDigestAccumulator::new();
                        let mut count = 0u64;
                        for path in paths {
                            check_verification_cancelled(&cancel_bg)?;
                            reader.stream_part_rows(
                                &path,
                                MIGRATION_STREAM_BATCH_SIZE,
                                |batch| {
                                    check_verification_cancelled(&cancel_bg)?;
                                    for row in &batch {
                                        check_verification_cancelled(&cancel_bg)?;
                                        if level == VerificationLevel::L3FullHash
                                            || (level == VerificationLevel::L2Sampled
                                                && count < L2_SAMPLE_LIMIT as u64)
                                        {
                                            acc.add_zqlb_row(row, &[]);
                                        }
                                        count += 1;
                                    }
                                    Ok(())
                                },
                            )?;
                        }
                        let digest = matches!(
                            level,
                            VerificationLevel::L2Sampled | VerificationLevel::L3FullHash
                        )
                        .then(|| acc.finish());
                        Ok((count, digest))
                    })
                })
                .await
                .map_err(|e| {
                    ZqlError::internal(format!("Migration verify reader task failed: {e}"))
                })??
            } else if let Some(src) = source_conn.as_ref() {
                let src_dialect = self.dialects.dialect_for(src.db_type, &src.jdbc_url);
                let src_qualified = qualify_table_name(
                    src_dialect.as_ref(),
                    job.source_schema.as_deref(),
                    &item.source_name,
                );
                self.compute_table_verification(
                    src.id,
                    src_dialect.as_ref(),
                    &src_qualified,
                    level,
                    cancel,
                )
                .await?
            } else {
                return Err(ZqlError::bad_request(
                    MigrationMsg::VerifyMissingSource.text(),
                ));
            };

            let (target_rows, target_digest) = self
                .compute_table_verification(
                    target_conn_id,
                    target_dialect.as_ref(),
                    &target_qualified,
                    level,
                    cancel,
                )
                .await?;

            let count_match = source_rows == target_rows;
            let hash_match = match (&source_digest, &target_digest) {
                (Some(s), Some(t)) => s == t,
                _ => true,
            };
            let passed = count_match && hash_match;
            if !passed {
                all_passed = false;
            }
            let message = if passed {
                i18n::format_verify_passed(level.as_str(), target_rows)
            } else if !count_match {
                i18n::format_verify_row_mismatch(source_rows, target_rows)
            } else {
                i18n::format_verify_digest_mismatch(
                    source_digest.as_deref().unwrap_or("-"),
                    target_digest.as_deref().unwrap_or("-"),
                )
            };

            let table_res = TableVerificationResult {
                source_name: item.source_name.clone(),
                target_name: item.target_name.clone(),
                level,
                source_rows,
                target_rows,
                source_digest,
                target_digest,
                passed,
                message,
            };
            let v_status = if passed { "PASSED" } else { "FAILED" };
            let detail_json = serde_json::to_string(&table_res).ok();
            self.store.with_conn(|conn| {
                conn.execute(
                    "UPDATE migration_item SET verify_status = ?1, verify_detail_json = ?2 WHERE id = ?3",
                    params![v_status, detail_json, item.id],
                )
                .map_err(sqlite_err)?;
                Ok(())
            })?;
            results.push(table_res);
        }

        check_verification_cancelled(cancel)?;
        let report = MigrationVerificationReport {
            job_id,
            level,
            passed: all_passed,
            verified_at: Utc::now().to_rfc3339(),
            tables: results,
        };
        let status_str = if all_passed { "PASSED" } else { "FAILED" };
        let report_json = serde_json::to_string(&report).ok();
        self.store.with_conn(|conn| {
            conn.execute(
                "UPDATE migration_job SET verify_status = ?1, verify_report_json = ?2 WHERE id = ?3",
                params![status_str, report_json, job_id],
            )
            .map_err(sqlite_err)?;
            Ok(())
        })?;

        Ok(report)
    }

    /// Generate a Markdown migration & verification report for a job.
    pub fn generate_markdown_report(&self, job_id: i64) -> ZqlResult<String> {
        let job = self.get_job(job_id)?;
        let items = self.list_job_items(job_id)?;
        let report: Option<MigrationVerificationReport> = job
            .verify_report_json
            .as_deref()
            .and_then(|s| serde_json::from_str(s).ok());
        Ok(i18n::format_markdown_report(&job, &items, report.as_ref()))
    }

    pub fn get_job(&self, job_id: i64) -> ZqlResult<MigrationJobRecord> {
        self.store.with_conn(|conn| {
            conn.query_row(
                "SELECT id, mode, source_kind, source_connection_id, source_artifact_id, source_db_type, source_schema,
                        target_connection_id, target_db_type, target_schema, output_artifact_id,
                        conflict_mode, options_json, assessment_json, snapshot_token, status, phase,
                        total_items, completed_items, failed_items, total_rows, migrated_rows, migrated_bytes,
                        verify_status, verify_report_json, actor, started_at, finished_at, created_at
                 FROM migration_job WHERE id = ?1",
                params![job_id],
                map_job_row,
            )
            .map_err(|_| ZqlError::new(404, ErrorCode::NotFound, i18n::format_job_not_found(job_id)))
        })
    }

    pub fn list_jobs(&self, limit: usize) -> ZqlResult<Vec<MigrationJobRecord>> {
        self.store.with_conn(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT id, mode, source_kind, source_connection_id, source_artifact_id, source_db_type, source_schema,
                            target_connection_id, target_db_type, target_schema, output_artifact_id,
                            conflict_mode, options_json, assessment_json, snapshot_token, status, phase,
                            total_items, completed_items, failed_items, total_rows, migrated_rows, migrated_bytes,
                            verify_status, verify_report_json, actor, started_at, finished_at, created_at
                     FROM migration_job ORDER BY id DESC LIMIT ?1",
                )
                .map_err(sqlite_err)?;
            let rows = stmt
                .query_map(params![limit as i64], map_job_row)
                .map_err(sqlite_err)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(sqlite_err)
        })
    }

    pub fn list_job_items(&self, job_id: i64) -> ZqlResult<Vec<MigrationItemRecord>> {
        self.store.with_conn(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT id, job_id, item_kind, source_name, target_name, table_id, execution_order,
                            status, source_rows, migrated_rows, migrated_bytes, total_parts, completed_parts,
                            checkpoint_json, ddl_json, warnings_json, verify_status, verify_detail_json,
                            error_message, started_at, finished_at
                     FROM migration_item WHERE job_id = ?1 ORDER BY execution_order ASC, id ASC",
                )
                .map_err(sqlite_err)?;
            let rows = stmt
                .query_map(params![job_id], map_item_row)
                .map_err(sqlite_err)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(sqlite_err)
        })
    }

    pub fn get_artifact(&self, artifact_id: i64) -> ZqlResult<MigrationArtifactRecord> {
        self.store.with_conn(|conn| {
            conn.query_row(
                "SELECT id, name, file_path, storage_profile_id, remote_path, file_size, checksum,
                        source_db_type, source_version, source_schema, format_version,
                        table_count, total_rows, total_bytes, manifest_json, owner_user_id, created_at, expires_at
                 FROM migration_artifact WHERE id = ?1",
                params![artifact_id],
                map_artifact_row,
            )
            .map_err(|_| {
                ZqlError::new(
                    404,
                    ErrorCode::NotFound,
                    i18n::format_artifact_not_found(artifact_id),
                )
            })
        })
    }

    pub fn list_artifacts(&self, limit: usize) -> ZqlResult<Vec<MigrationArtifactRecord>> {
        self.store.with_conn(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT id, name, file_path, storage_profile_id, remote_path, file_size, checksum,
                            source_db_type, source_version, source_schema, format_version,
                            table_count, total_rows, total_bytes, manifest_json, owner_user_id, created_at, expires_at
                     FROM migration_artifact ORDER BY id DESC LIMIT ?1",
                )
                .map_err(sqlite_err)?;
            let rows = stmt
                .query_map(params![limit as i64], map_artifact_row)
                .map_err(sqlite_err)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(sqlite_err)
        })
    }

    async fn load_source_from_connection(
        &self,
        connection_id: i64,
        schema: Option<&str>,
        filter_tables: &[String],
    ) -> ZqlResult<LoadedMigrationSource> {
        let conn = self.store.get_connection(connection_id)?;
        let objs = self
            .engine
            .metadata
            .list_all_objects(connection_id, schema)
            .await?;

        let mut program_warnings = Vec::new();
        let mut table_names = Vec::new();
        for o in objs {
            let kind = o.object_type.to_ascii_uppercase();
            if kind == "TABLE" {
                if filter_tables.is_empty()
                    || filter_tables
                        .iter()
                        .any(|f| f.eq_ignore_ascii_case(&o.name))
                {
                    table_names.push((o.schema_name.clone(), o.name.clone()));
                }
            } else if matches!(
                kind.as_str(),
                "VIEW" | "PROCEDURE" | "FUNCTION" | "TRIGGER" | "PACKAGE"
            ) {
                program_warnings.push(i18n::format_program_object_warning(&kind, &o.name));
            }
        }

        let mut details = Vec::with_capacity(table_names.len());
        for (s, name) in table_names {
            let detail = self
                .engine
                .metadata
                .object_detail(connection_id, s.as_deref().or(schema), &name)
                .await?;
            details.push(detail);
        }

        Ok((
            conn.db_type,
            schema.map(str::to_string),
            details,
            program_warnings,
        ))
    }

    async fn load_source_from_artifact(
        &self,
        artifact_id: i64,
        filter_tables: &[String],
    ) -> ZqlResult<LoadedMigrationSource> {
        let artifact = self.get_artifact(artifact_id)?;
        let filter_owned: Vec<String> = filter_tables.to_vec();
        let locale = zql_core::i18n::current_locale();
        tokio::task::spawn_blocking(move || -> ZqlResult<LoadedMigrationSource> {
            zql_core::i18n::with_locale(locale, || {
                artifacts::check_digest(&artifact)?;
                let mut reader = ZqlPackageReader::open(Path::new(&artifact.file_path))?;
                reader.verify_metadata_and_schema()?;
                let tables: Vec<ObjectDetail> = reader
                    .schema
                    .tables
                    .into_iter()
                    .filter(|t| {
                        filter_owned.is_empty()
                            || filter_owned.iter().any(|f| f.eq_ignore_ascii_case(&t.name))
                    })
                    .collect();
                Ok((
                    reader.schema.source_db_type,
                    reader.schema.source_schema,
                    tables,
                    Vec::new(),
                ))
            })
        })
        .await
        .map_err(|e| ZqlError::internal(format!("Migration artifact load task failed: {e}")))?
    }

    async fn prepare_target_table(
        &self,
        target: &ConnectionProfile,
        target_schema: Option<&str>,
        tbl: &TableAssessment,
        conflict_mode: MigrationConflictMode,
        options: &MigrationOptions,
    ) -> ZqlResult<TablePrepOutcome> {
        let target_conn_id = target.id;
        let target_db_type = target.db_type;
        let target_dialect = self.dialects.dialect_for(target_db_type, &target.jdbc_url);
        // Invalidate target metadata cache before existence check so Fail/Skip never rely on stale data (P2-12).
        self.engine
            .metadata
            .invalidate_connection(target_conn_id)
            .await;
        let existing = self
            .engine
            .metadata
            .list_all_objects(target_conn_id, target_schema)
            .await?;
        let target_key = overlap::object_key(target, &tbl.target_name);
        let exists = existing.iter().any(|o| {
            o.object_type.eq_ignore_ascii_case("TABLE")
                && overlap::object_key(target, &o.name) == target_key
        });

        let qualified =
            qualify_table_name(target_dialect.as_ref(), target_schema, &tbl.target_name);
        if exists {
            match conflict_mode {
                MigrationConflictMode::Fail => {
                    return Err(ZqlError::conflict(
                        ErrorCode::SchemaObjectAlreadyExists,
                        i18n::format_target_table_exists_fail(&tbl.target_name),
                    ));
                }
                MigrationConflictMode::Skip => {
                    return Ok(TablePrepOutcome::Skipped);
                }
                MigrationConflictMode::Truncate => {
                    let sql = if target_db_type == DbType::Sqlite {
                        format!("DELETE FROM {qualified}")
                    } else {
                        format!("TRUNCATE TABLE {qualified}")
                    };
                    self.exec_ddl(target, sql).await?;
                    return Ok(TablePrepOutcome::Proceed {
                        index_warnings: Vec::new(),
                    });
                }
                MigrationConflictMode::Recreate => {
                    let drop_sql = target_dialect.drop_table_sql(target_schema, &tbl.target_name);
                    self.exec_ddl(target, drop_sql).await?;
                }
            }
        }

        self.exec_ddl(target, tbl.target_create_ddl.clone()).await?;

        let mut index_warnings = Vec::new();
        let mut unique_index_errors = Vec::new();
        if options.create_indexes {
            for idx_ddl in &tbl.target_index_ddls {
                let is_unique = is_unique_index_ddl(idx_ddl);
                if let Err(err) = self.exec_ddl(target, idx_ddl.clone()).await {
                    tracing::warn!(
                        target_table = %tbl.target_name,
                        unique = is_unique,
                        ddl = %idx_ddl,
                        error = %err.message,
                        "Migration target index creation failed"
                    );
                    if is_unique {
                        let msg = i18n::format_unique_index_create_failed(
                            &tbl.target_name,
                            idx_ddl,
                            &err.message,
                        );
                        unique_index_errors.push(msg);
                    } else {
                        index_warnings.push(i18n::format_index_create_failed(
                            &tbl.target_name,
                            idx_ddl,
                            &err.message,
                        ));
                    }
                }
            }
        }
        self.engine
            .metadata
            .invalidate_connection(target_conn_id)
            .await;
        if !unique_index_errors.is_empty() {
            return Err(ZqlError::bad_request(unique_index_errors.join("; ")));
        }
        Ok(TablePrepOutcome::Proceed { index_warnings })
    }

    fn append_item_warnings(&self, item_id: i64, new_warnings: &[String]) -> ZqlResult<()> {
        if new_warnings.is_empty() {
            return Ok(());
        }
        self.store.with_conn(|conn| {
            let existing: Option<String> = conn
                .query_row(
                    "SELECT warnings_json FROM migration_item WHERE id = ?1",
                    params![item_id],
                    |row| row.get(0),
                )
                .map_err(sqlite_err)?;
            let mut list: Vec<String> = existing
                .as_deref()
                .and_then(|s| serde_json::from_str(s).ok())
                .unwrap_or_default();
            list.extend(new_warnings.iter().cloned());
            let encoded = serde_json::to_string(&list).ok();
            conn.execute(
                "UPDATE migration_item SET warnings_json = ?1 WHERE id = ?2",
                params![encoded, item_id],
            )
            .map_err(sqlite_err)?;
            Ok(())
        })
    }

    async fn exec_ddl(&self, target: &ConnectionProfile, sql: String) -> ZqlResult<()> {
        let pooled = self.engine.pools.borrow(target.id).await?;
        self.engine.pools.ensure_current(target)?;
        pooled
            .session()
            .execute_update(&sql, &[], 120, CancellationToken::new())
            .await?;
        Ok(())
    }

    async fn compute_table_verification(
        &self,
        connection_id: i64,
        dialect: &dyn zql_dialects::DatabaseDialect,
        qualified_table: &str,
        level: VerificationLevel,
        cancel: &CancellationToken,
    ) -> ZqlResult<(u64, Option<String>)> {
        check_verification_cancelled(cancel)?;
        let pooled = self.engine.pools.borrow(connection_id).await?;
        let count_qr = pooled
            .session()
            .execute_query(
                &format!("SELECT COUNT(*) FROM {qualified_table}"),
                &[],
                1,
                120,
                cancel.clone(),
            )
            .await?;
        let count = count_qr
            .rows
            .first()
            .and_then(|r| r.first())
            .and_then(|v| match v {
                CellValue::Int(i) => u64::try_from(*i).ok(),
                CellValue::Float(f) => Some(*f as u64),
                CellValue::String(s) => s.parse().ok(),
                _ => None,
            })
            .unwrap_or(0);

        let digest = match level {
            VerificationLevel::None | VerificationLevel::L1Count => None,
            VerificationLevel::L2Sampled => {
                let paged = dialect.page_query(
                    &format!("SELECT * FROM {qualified_table}"),
                    L2_SAMPLE_LIMIT,
                    0,
                );
                let mut qr = pooled
                    .session()
                    .execute_query(&paged, &[], L2_SAMPLE_LIMIT, 180, cancel.clone())
                    .await?;
                crate::strip_pagination_helper_column(&mut qr, dialect);
                let mut acc = RowDigestAccumulator::new();
                for (row_idx, row) in qr.rows.iter().enumerate() {
                    acc.add_row_with_binary_predicate(row, |col_idx| {
                        qr.is_binary_cell(row_idx, col_idx)
                    });
                }
                Some(acc.finish())
            }
            VerificationLevel::L3FullHash => {
                let mut acc = RowDigestAccumulator::new();
                let base_sql = format!("SELECT * FROM {qualified_table}");
                if pooled.session().supports_streaming_batches() {
                    let (batch_tx, mut batch_rx) = tokio::sync::mpsc::channel::<QueryBatch>(4);
                    let query_fut = pooled.session().query_batches(
                        &base_sql,
                        &[],
                        0,
                        MIGRATION_STREAM_BATCH_SIZE,
                        3600,
                        cancel.clone(),
                        batch_tx,
                    );
                    let hash_fut = async {
                        while let Some(batch) = batch_rx.recv().await {
                            if let Err(err) = check_verification_cancelled(cancel) {
                                drop(batch_rx);
                                return Err(err);
                            }
                            for (row_idx, row) in batch.rows.iter().enumerate() {
                                if let Err(err) = check_verification_cancelled(cancel) {
                                    drop(batch_rx);
                                    return Err(err);
                                }
                                acc.add_row_with_binary_predicate(row, |col_idx| {
                                    batch.is_binary_cell(row_idx, col_idx)
                                });
                            }
                        }
                        Ok::<(), ZqlError>(())
                    };
                    let (query_res, hash_res) = tokio::join!(query_fut, hash_fut);
                    hash_res?;
                    query_res?;
                } else {
                    let mut offset = 0usize;
                    loop {
                        check_verification_cancelled(cancel)?;
                        let paged =
                            dialect.page_query(&base_sql, MIGRATION_READ_CHUNK_SIZE, offset);
                        let mut qr = pooled
                            .session()
                            .execute_query(
                                &paged,
                                &[],
                                MIGRATION_READ_CHUNK_SIZE,
                                300,
                                cancel.clone(),
                            )
                            .await?;
                        crate::strip_pagination_helper_column(&mut qr, dialect);
                        let page_len = qr.rows.len();
                        for (row_idx, row) in qr.rows.iter().enumerate() {
                            check_verification_cancelled(cancel)?;
                            acc.add_row_with_binary_predicate(row, |col_idx| {
                                qr.is_binary_cell(row_idx, col_idx)
                            });
                        }
                        if page_len < MIGRATION_READ_CHUNK_SIZE {
                            break;
                        }
                        offset += page_len;
                    }
                }
                Some(acc.finish())
            }
        };

        Ok((count, digest))
    }

    fn update_job_phase(&self, job_id: i64, phase: &str) -> ZqlResult<()> {
        self.store.with_conn(|conn| {
            conn.execute(
                "UPDATE migration_job SET phase = ?1 WHERE id = ?2",
                params![phase, job_id],
            )
            .map_err(sqlite_err)?;
            Ok(())
        })
    }

    fn update_item_status(
        &self,
        item_id: i64,
        status: &str,
        rows: i64,
        bytes: i64,
        completed_parts: Option<i32>,
    ) -> ZqlResult<()> {
        update_item_status_in_store(&self.store, item_id, status, rows, bytes, completed_parts)
    }

    fn update_item_failed(&self, item_id: i64, msg: &str) -> ZqlResult<()> {
        update_item_failed_in_store(&self.store, item_id, msg)
    }

    fn finalize_job_counts(&self, job_id: i64, cancelled: bool) -> ZqlResult<()> {
        let items = self.list_job_items(job_id)?;
        let completed = items
            .iter()
            .filter(|i| i.status == "COMPLETED" || i.status == "SKIPPED")
            .count() as i64;
        let failed = items.iter().filter(|i| i.status == "FAILED").count() as i64;
        let migrated_rows: i64 = items.iter().map(|i| i.migrated_rows).sum();
        let migrated_bytes: i64 = items.iter().map(|i| i.migrated_bytes).sum();
        let status = if cancelled {
            "CANCELLED"
        } else if failed > 0 && completed == 0 {
            "FAILED"
        } else if failed > 0 {
            "PARTIAL_SUCCESS"
        } else {
            "COMPLETED"
        };
        let now = Utc::now().to_rfc3339();
        self.store.with_conn(|conn| {
            conn.execute(
                "UPDATE migration_job
                 SET status = CASE WHEN mode='EXPORT_ARTIFACT' AND ?1='PARTIAL_SUCCESS'
                                   THEN 'FAILED' ELSE ?1 END,
                     phase = 'DONE', completed_items = ?2, failed_items = ?3,
                     total_rows = ?4, migrated_rows = ?4, migrated_bytes = ?5, finished_at = ?6
                 WHERE id = ?7",
                params![
                    status,
                    completed,
                    failed,
                    migrated_rows,
                    migrated_bytes,
                    &now,
                    job_id
                ],
            )
            .map_err(sqlite_err)?;
            Ok(())
        })
    }
}

type LoadedMigrationSource = (DbType, Option<String>, Vec<ObjectDetail>, Vec<String>);

enum TablePrepOutcome {
    Proceed { index_warnings: Vec<String> },
    Skipped,
}

fn is_unique_index_ddl(sql: &str) -> bool {
    let mut parts = sql.split_whitespace();
    matches!(
        (parts.next(), parts.next(), parts.next()),
        (Some(a), Some(b), Some(c))
            if a.eq_ignore_ascii_case("CREATE")
                && b.eq_ignore_ascii_case("UNIQUE")
                && c.eq_ignore_ascii_case("INDEX")
    )
}

fn check_verification_cancelled(cancel: &CancellationToken) -> ZqlResult<()> {
    if cancel.is_cancelled() {
        return Err(ZqlError::new(
            409,
            ErrorCode::SqlCancelled,
            MigrationMsg::VerifyCancelled.text(),
        ));
    }
    Ok(())
}

fn enforce_target_write_policy(
    target: &ConnectionProfile,
    options: &MigrationOptions,
) -> ZqlResult<()> {
    ExecutionGuard::check_execution(
        target,
        zql_core::StatementKind::Ddl,
        options.production_confirmation.as_deref(),
        &[],
        false,
    )
}

fn supports_generated_columns_ddl(db_type: DbType) -> bool {
    matches!(
        db_type,
        DbType::Sqlite
            | DbType::PostgreSql
            | DbType::MySql
            | DbType::MariaDb
            | DbType::OceanBaseMySql
    )
}

fn generated_column_storage_keyword(col: &ColumnInfo, db_type: DbType) -> &'static str {
    let upper = col.extra.as_deref().unwrap_or("").to_ascii_uppercase();
    if db_type == DbType::PostgreSql || upper.contains("STORED") || upper.contains("PERSISTENT") {
        "STORED"
    } else {
        "VIRTUAL"
    }
}

fn identifier_case_breaks_expressions(
    detail: &ObjectDetail,
    target_db_type: DbType,
    policy: IdentifierCasePolicy,
) -> bool {
    if policy == IdentifierCasePolicy::Preserve
        || target_db_type == DbType::Sqlite
        || target_db_type.is_mysql_compatible()
    {
        return false;
    }
    detail
        .columns
        .iter()
        .any(|c| policy.apply(&c.name) != c.name)
}

fn build_table_assessment(
    detail: &ObjectDetail,
    source_db_type: DbType,
    target_db_type: DbType,
    target_jdbc_url: &str,
    target_schema: Option<&str>,
    options: &MigrationOptions,
    dialects: &DialectRegistry,
) -> TableAssessment {
    let target_dialect = dialects.dialect_for(target_db_type, target_jdbc_url);
    let target_name = options.identifier_case_policy.apply(&detail.name);
    let same_dialect = source_db_type == target_db_type;
    let case_breaks_expr =
        identifier_case_breaks_expressions(detail, target_db_type, options.identifier_case_policy);
    let mut column_mappings = Vec::with_capacity(detail.columns.len());
    let mut col_defs = Vec::with_capacity(detail.columns.len());
    let mut pk_cols = Vec::new();
    let mut warnings = Vec::new();
    let mut blocking_issues = Vec::new();

    for col in &detail.columns {
        let target_col = options.identifier_case_policy.apply(&col.name);
        let canonical = normalize_type(&col.type_name);
        let override_key = format!("{}.{}", detail.name, col.name);
        let (target_type, overridden) =
            if let Some(ov) = options.column_type_overrides.get(&override_key) {
                (ov.clone(), true)
            } else {
                let mapped = map_type_to_dialect(&canonical, target_db_type);
                if canonical.kind == CanonicalTypeKind::Unknown {
                    warnings.push(i18n::format_unknown_type_fallback(
                        &detail.name,
                        &col.name,
                        &col.type_name,
                        &mapped,
                    ));
                }
                (mapped, false)
            };

        let is_generated = zql_engine::data_edit::is_generated_column(col);
        let preserved_gen_expr = if is_generated
            && same_dialect
            && supports_generated_columns_ddl(target_db_type)
            && !case_breaks_expr
        {
            col.generated_expression
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        } else {
            None
        };

        if is_generated && preserved_gen_expr.is_none() {
            blocking_issues.push(i18n::format_generated_column_unsupported_blocking(
                &detail.name,
                &col.name,
                target_db_type.label(),
            ));
        }

        let def = if target_db_type == DbType::ClickHouse {
            // ClickHouse columns are non-nullable by default; nullable non-PK columns wrap in Nullable(T).
            let ch_type = if col.nullable
                && !col.primary_key
                && !target_type
                    .trim()
                    .to_ascii_lowercase()
                    .starts_with("nullable(")
            {
                format!("Nullable({target_type})")
            } else {
                target_type.clone()
            };
            format!(
                "{} {}",
                target_dialect.quote_identifier(&target_col),
                ch_type
            )
        } else {
            let mut d = format!(
                "{} {}",
                target_dialect.quote_identifier(&target_col),
                target_type
            );
            if let Some(expr) = preserved_gen_expr {
                let storage = generated_column_storage_keyword(col, target_db_type);
                d.push_str(&format!(" GENERATED ALWAYS AS ({expr}) {storage}"));
            }
            if !col.nullable {
                d.push_str(" NOT NULL");
            }
            d
        };
        col_defs.push(def);
        if col.primary_key {
            pk_cols.push(target_dialect.quote_identifier(&target_col));
        }

        column_mappings.push(ColumnTypeMappingPreview {
            source_column: col.name.clone(),
            target_column: target_col,
            source_type: col.type_name.clone(),
            canonical_kind: canonical.kind,
            target_type,
            overridden,
            is_generated,
        });
    }

    if !column_mappings.is_empty() && column_mappings.iter().all(|c| c.is_generated) {
        blocking_issues.push(i18n::format_all_columns_generated_blocking(&detail.name));
    }

    let qualified_target = qualify_table_name(target_dialect.as_ref(), target_schema, &target_name);
    let target_create_ddl = if target_db_type == DbType::ClickHouse {
        // ClickHouse requires MergeTree ENGINE + ORDER BY and forbids inline PRIMARY KEY in column list (P2-12).
        let engine_clause = if pk_cols.is_empty() {
            "ENGINE = MergeTree() ORDER BY tuple()".to_string()
        } else {
            let pk_list = pk_cols.join(", ");
            format!("ENGINE = MergeTree() PRIMARY KEY ({pk_list}) ORDER BY ({pk_list})")
        };
        format!(
            "CREATE TABLE {} (\n  {}\n) {engine_clause}",
            qualified_target,
            col_defs.join(",\n  ")
        )
    } else {
        if !pk_cols.is_empty() {
            col_defs.push(format!("PRIMARY KEY ({})", pk_cols.join(", ")));
        }
        format!(
            "CREATE TABLE {} (\n  {}\n)",
            qualified_target,
            col_defs.join(",\n  ")
        )
    };

    let mut target_index_ddls = Vec::new();
    for idx in &detail.indexes {
        if idx.primary_key_backing {
            continue;
        }
        if target_db_type == DbType::ClickHouse {
            if idx.unique && options.create_indexes {
                blocking_issues.push(i18n::format_unique_index_unsupported_blocking(
                    &detail.name,
                    &idx.name,
                    target_db_type.label(),
                ));
            } else {
                warnings.push(i18n::format_index_unsupported_warning(
                    &detail.name,
                    &idx.name,
                    target_db_type.label(),
                ));
            }
            continue;
        }

        let has_filter = idx
            .filter_condition
            .as_deref()
            .is_some_and(|f| !f.trim().is_empty());
        let is_special = idx.has_expressions || has_filter || idx.columns.is_empty();
        let idx_name = options
            .identifier_case_policy
            .apply(&format!("idx_{}_{}", target_name, idx.name));

        if !is_special {
            let mapped_cols: Vec<String> = idx
                .columns
                .iter()
                .map(|c| options.identifier_case_policy.apply(c))
                .collect();
            target_index_ddls.push(target_dialect.create_index_sql(
                target_schema,
                &target_name,
                &idx_name,
                &mapped_cols,
                idx.unique,
            ));
        } else {
            let rewritten = if same_dialect && !case_breaks_expr {
                idx.definition_sql.as_deref().and_then(|def_sql| {
                    zql_dialects::rewrite_same_dialect_index_ddl(
                        def_sql,
                        target_dialect.as_ref(),
                        target_schema,
                        &target_name,
                        &idx_name,
                    )
                })
            } else {
                None
            };
            if let Some(ddl) = rewritten {
                target_index_ddls.push(ddl);
            } else if idx.unique && options.create_indexes {
                blocking_issues.push(i18n::format_unique_index_unsupported_blocking(
                    &detail.name,
                    &idx.name,
                    target_db_type.label(),
                ));
            } else {
                warnings.push(i18n::format_index_unsupported_warning(
                    &detail.name,
                    &idx.name,
                    target_db_type.label(),
                ));
            }
        }
    }

    TableAssessment {
        source_name: detail.name.clone(),
        target_name,
        estimated_rows: None,
        column_mappings,
        target_create_ddl,
        target_index_ddls,
        warnings,
        blocking_issues,
    }
}

#[allow(clippy::too_many_arguments)]
async fn copy_table_direct(
    engine: &EngineHub,
    dialects: &DialectRegistry,
    source: &ConnectionProfile,
    source_schema: Option<&str>,
    target: &ConnectionProfile,
    target_schema: Option<&str>,
    tbl: &TableAssessment,
    detail: Option<&ObjectDetail>,
    _options: &MigrationOptions,
    cancel: &CancellationToken,
) -> ZqlResult<(u64, u64)> {
    let source_dialect = dialects.dialect_for(source.db_type, &source.jdbc_url);
    let src_qualified =
        qualify_table_name(source_dialect.as_ref(), source_schema, &tbl.source_name);
    let base_sql = build_ordered_select_sql(source_dialect.as_ref(), &src_qualified, detail);

    let writable_indices: Vec<usize> = tbl
        .column_mappings
        .iter()
        .enumerate()
        .filter(|(_, c)| !c.is_generated)
        .map(|(i, _)| i)
        .collect();
    if writable_indices.is_empty() {
        return Err(ZqlError::bad_request(
            i18n::format_all_columns_generated_blocking(&tbl.source_name),
        ));
    }
    let all_col_kinds = target_column_canonical_kinds(tbl);
    let target_cols: Vec<String> = writable_indices
        .iter()
        .map(|&i| tbl.column_mappings[i].target_column.clone())
        .collect();
    let target_col_kinds: Vec<CanonicalTypeKind> =
        writable_indices.iter().map(|&i| all_col_kinds[i]).collect();
    let col_hints: Vec<Option<&ColumnInfo>> = tbl
        .column_mappings
        .iter()
        .map(|m| {
            detail.and_then(|d| {
                d.columns
                    .iter()
                    .find(|c| c.name.eq_ignore_ascii_case(&m.source_column))
            })
        })
        .collect();

    let same_sqlite_db = source.db_type == DbType::Sqlite
        && target.db_type == DbType::Sqlite
        && (source.id == target.id || source.jdbc_url == target.jdbc_url);

    let mut tx_writer = TableTxBatchWriter::open(
        engine,
        dialects,
        target,
        target_schema,
        &tbl.target_name,
        &target_cols,
        &target_col_kinds,
    )
    .await?;

    let copy_res: ZqlResult<()> = async {
        let can_stream = if same_sqlite_db {
            false
        } else {
            let probe_pooled = engine.pools.borrow(source.id).await?;
            engine.pools.ensure_current(source)?;
            probe_pooled.session().supports_streaming_batches()
        };

        if can_stream {
            let src_pooled = engine.pools.borrow(source.id).await?;
            engine.pools.ensure_current(source)?;
            let (batch_tx, mut batch_rx) = tokio::sync::mpsc::channel::<QueryBatch>(4);
            let query_fut = src_pooled.session().query_batches(
                &base_sql,
                &[],
                0,
                MIGRATION_STREAM_BATCH_SIZE,
                3600,
                cancel.clone(),
                batch_tx,
            );
            let write_fut = async {
                while let Some(batch) = batch_rx.recv().await {
                    if cancel.is_cancelled() {
                        drop(batch_rx);
                        return Err(ZqlError::new(
                            499,
                            ErrorCode::SqlCancelled,
                            MigrationMsg::MigrationCancelled.text(),
                        ));
                    }
                    let cells_rows: Vec<Vec<ZqlbCell>> = batch
                        .rows
                        .iter()
                        .enumerate()
                        .map(|(row_idx, r)| {
                            writable_indices
                                .iter()
                                .map(|&ci| {
                                    let v = r.get(ci).unwrap_or(&CellValue::Null);
                                    ZqlbCell::from_cell_value_typed(
                                        v,
                                        col_hints.get(ci).copied().flatten(),
                                        batch.is_binary_cell(row_idx, ci),
                                    )
                                })
                                .collect()
                        })
                        .collect();
                    if let Err(err) = tx_writer.write_rows(&cells_rows, cancel).await {
                        drop(batch_rx);
                        return Err(err);
                    }
                }
                Ok::<(), ZqlError>(())
            };
            let (query_res, write_res) = tokio::join!(query_fut, write_fut);
            write_res?;
            query_res?;
            return Ok(());
        }

        // Non-streaming driver (Oracle/Dameng/H2/ClickHouse) or same-file SQLite:
        // Prefer Keyset Seek (`WHERE pk > last ORDER BY pk ASC`) to avoid O(N^2) OFFSET scans,
        // releasing the source session before each target write batch.
        let keyset_pk = single_stable_pk_column(detail);
        let mut last_pk: Option<CellValue> = None;
        let mut offset = 0usize;

        loop {
            if cancel.is_cancelled() {
                return Err(ZqlError::new(
                    499,
                    ErrorCode::SqlCancelled,
                    MigrationMsg::MigrationCancelled.text(),
                ));
            }
            let (paged_sql, used_keyset) = match keyset_pk {
                Some((_, pk_col)) => match build_keyset_page_query(
                    source_dialect.as_ref(),
                    &src_qualified,
                    pk_col,
                    last_pk.as_ref(),
                    MIGRATION_READ_CHUNK_SIZE,
                ) {
                    Some(q) => (q, true),
                    None => (
                        source_dialect.page_query(&base_sql, MIGRATION_READ_CHUNK_SIZE, offset),
                        false,
                    ),
                },
                None => (
                    source_dialect.page_query(&base_sql, MIGRATION_READ_CHUNK_SIZE, offset),
                    false,
                ),
            };
            let mut qr = {
                let pooled = engine.pools.borrow(source.id).await?;
                engine.pools.ensure_current(source)?;
                pooled
                    .session()
                    .execute_query(
                        &paged_sql,
                        &[],
                        MIGRATION_READ_CHUNK_SIZE,
                        300,
                        cancel.clone(),
                    )
                    .await?
            };
            if !used_keyset {
                crate::strip_pagination_helper_column(&mut qr, source_dialect.as_ref());
            }
            let page_len = qr.rows.len();
            if page_len == 0 {
                break;
            }

            let cells_rows: Vec<Vec<ZqlbCell>> = qr
                .rows
                .iter()
                .enumerate()
                .map(|(row_idx, r)| {
                    writable_indices
                        .iter()
                        .map(|&ci| {
                            let v = r.get(ci).unwrap_or(&CellValue::Null);
                            ZqlbCell::from_cell_value_typed(
                                v,
                                col_hints.get(ci).copied().flatten(),
                                qr.is_binary_cell(row_idx, ci),
                            )
                        })
                        .collect()
                })
                .collect();

            tx_writer.write_rows(&cells_rows, cancel).await?;

            if page_len < MIGRATION_READ_CHUNK_SIZE {
                break;
            }
            offset += page_len;
            if used_keyset
                && let Some((pk_idx, _)) = keyset_pk
                && let Some(last_row) = qr.rows.last()
                && let Some(pk_val) = last_row.get(pk_idx)
                && !matches!(pk_val, CellValue::Null)
            {
                last_pk = Some(pk_val.clone());
            } else if used_keyset {
                last_pk = None;
            }
        }
        Ok(())
    }
    .await;

    if let Err(err) = copy_res {
        tx_writer.rollback().await;
        return Err(err);
    }

    tx_writer.finish().await
}

enum PartStreamEvent {
    Batch(Vec<Vec<ZqlbCell>>),
    PartFinished,
}

#[allow(clippy::too_many_arguments)]
async fn import_table_from_artifact(
    engine: &EngineHub,
    dialects: &DialectRegistry,
    artifact_path: &Path,
    table_id: &str,
    target: &ConnectionProfile,
    target_schema: Option<&str>,
    tbl: &TableAssessment,
    _options: &MigrationOptions,
    cancel: &CancellationToken,
) -> ZqlResult<(u64, u64, i32)> {
    let writable_indices: Vec<usize> = tbl
        .column_mappings
        .iter()
        .enumerate()
        .filter(|(_, c)| !c.is_generated)
        .map(|(i, _)| i)
        .collect();
    if writable_indices.is_empty() {
        return Err(ZqlError::bad_request(
            i18n::format_all_columns_generated_blocking(&tbl.source_name),
        ));
    }
    let needs_projection = writable_indices.len() < tbl.column_mappings.len();
    let all_col_kinds = target_column_canonical_kinds(tbl);
    let target_cols: Vec<String> = writable_indices
        .iter()
        .map(|&i| tbl.column_mappings[i].target_column.clone())
        .collect();
    let target_col_kinds: Vec<CanonicalTypeKind> =
        writable_indices.iter().map(|&i| all_col_kinds[i]).collect();

    let mut tx_writer = TableTxBatchWriter::open(
        engine,
        dialects,
        target,
        target_schema,
        &tbl.target_name,
        &target_cols,
        &target_col_kinds,
    )
    .await?;

    let (event_tx, mut event_rx) = tokio::sync::mpsc::channel::<PartStreamEvent>(4);
    let path_owned = artifact_path.to_path_buf();
    let tid_owned = table_id.to_string();
    let cancel_reader = cancel.clone();
    let locale = zql_core::i18n::current_locale();
    let reader_handle = tokio::task::spawn_blocking(move || -> ZqlResult<()> {
        zql_core::i18n::with_locale(locale, || {
            let mut reader = ZqlPackageReader::open(&path_owned)?;
            let part_paths: Vec<String> = reader
                .manifest
                .parts
                .iter()
                .filter(|p| p.table_id == tid_owned)
                .map(|p| p.path.clone())
                .collect();
            for part_path in part_paths {
                if cancel_reader.is_cancelled() {
                    return Err(ZqlError::new(
                        499,
                        ErrorCode::SqlCancelled,
                        MigrationMsg::ImportCancelled.text(),
                    ));
                }
                reader.stream_part_rows(&part_path, MIGRATION_STREAM_BATCH_SIZE, |batch| {
                    if cancel_reader.is_cancelled() {
                        return Err(ZqlError::new(
                            499,
                            ErrorCode::SqlCancelled,
                            MigrationMsg::ImportCancelled.text(),
                        ));
                    }
                    if event_tx
                        .blocking_send(PartStreamEvent::Batch(batch))
                        .is_err()
                    {
                        return Err(ZqlError::new(
                            499,
                            ErrorCode::SqlCancelled,
                            MigrationMsg::ImportCancelled.text(),
                        ));
                    }
                    Ok(())
                })?;
                if event_tx
                    .blocking_send(PartStreamEvent::PartFinished)
                    .is_err()
                {
                    return Err(ZqlError::new(
                        499,
                        ErrorCode::SqlCancelled,
                        MigrationMsg::ImportCancelled.text(),
                    ));
                }
            }
            Ok(())
        })
    });

    let mut completed_parts = 0i32;
    let mut write_err: Option<ZqlError> = None;

    while let Some(ev) = event_rx.recv().await {
        if cancel.is_cancelled() {
            write_err = Some(ZqlError::new(
                499,
                ErrorCode::SqlCancelled,
                MigrationMsg::ImportCancelled.text(),
            ));
            break;
        }
        match ev {
            PartStreamEvent::Batch(rows) => {
                let res = if needs_projection {
                    let projected: Vec<Vec<ZqlbCell>> = rows
                        .into_iter()
                        .map(|r| {
                            writable_indices
                                .iter()
                                .map(|&ci| r.get(ci).cloned().unwrap_or(ZqlbCell::Null))
                                .collect()
                        })
                        .collect();
                    tx_writer.write_rows(&projected, cancel).await
                } else {
                    tx_writer.write_rows(&rows, cancel).await
                };
                if let Err(err) = res {
                    write_err = Some(err);
                    break;
                }
            }
            PartStreamEvent::PartFinished => {
                completed_parts += 1;
            }
        }
    }

    // Drop receiver BEFORE awaiting blocking reader so any in-flight `blocking_send` exits immediately.
    drop(event_rx);
    let reader_res = reader_handle
        .await
        .map_err(|e| ZqlError::internal(format!("Migration part reader task failed: {e}")))?;

    if let Some(err) = write_err {
        tx_writer.rollback().await;
        return Err(err);
    }
    if let Err(err) = reader_res {
        tx_writer.rollback().await;
        return Err(err);
    }

    let (total_rows, total_bytes) = tx_writer.finish().await?;
    Ok((total_rows, total_bytes, completed_parts))
}

enum TargetWriteSession {
    Dedicated {
        session: Arc<dyn DbSession>,
        _ssh_tunnel: Option<Arc<SshTunnelGuard>>,
    },
    Pooled(zql_engine::PooledSession),
}

impl TargetWriteSession {
    fn session(&self) -> &dyn DbSession {
        match self {
            Self::Dedicated { session, .. } => session.as_ref(),
            Self::Pooled(p) => p.session().as_ref(),
        }
    }

    fn mark_discard_if_pooled(&mut self) {
        if let Self::Pooled(p) = self {
            p.mark_broken();
        }
    }
}

/// Per-table dedicated-session transactional batch writer:
/// - Reuses a single `open_dedicated` connection (and active SSH tunnel) for the whole table.
/// - Commits explicit transactions every `MIGRATION_TX_COMMIT_ROWS` (2,000) rows when supported,
///   rolling back cleanly on any error or cancellation.
/// - Batches multi-row `VALUES` up to 1,000 rows / 32 MiB, or Oracle/Dameng `INSERT ALL` up to
///   50 rows / 256 KiB with automatic single-row fallback for large LOB / raw cells.
struct TableTxBatchWriter<'a> {
    engine: &'a EngineHub,
    target: &'a ConnectionProfile,
    dialect: Arc<dyn zql_dialects::DatabaseDialect>,
    write_session: TargetWriteSession,
    qualified_table: String,
    cols_clause: String,
    target_col_kinds: &'a [CanonicalTypeKind],
    supports_tx: bool,
    in_tx: bool,
    rows_in_tx: u64,
    total_rows: u64,
    total_bytes: u64,
}

impl<'a> TableTxBatchWriter<'a> {
    async fn open(
        engine: &'a EngineHub,
        dialects: &DialectRegistry,
        target: &'a ConnectionProfile,
        target_schema: Option<&str>,
        target_table: &str,
        target_cols: &[String],
        target_col_kinds: &'a [CanonicalTypeKind],
    ) -> ZqlResult<Self> {
        engine.pools.ensure_current(target)?;
        let dialect = dialects.dialect_for(target.db_type, &target.jdbc_url);
        let qualified_table = qualify_table_name(dialect.as_ref(), target_schema, target_table);
        let quoted_cols: Vec<String> = target_cols
            .iter()
            .map(|c| dialect.quote_identifier(c))
            .collect();
        let cols_clause = quoted_cols.join(", ");
        let supports_tx = dialect.supports_transactions();

        let write_session =
            if target.db_type == DbType::Sqlite && target.jdbc_url.contains(":memory:") {
                TargetWriteSession::Pooled(engine.pools.borrow(target.id).await?)
            } else {
                let (session, tunnel) = engine.pools.open_dedicated(target.id).await?;
                TargetWriteSession::Dedicated {
                    session,
                    _ssh_tunnel: tunnel,
                }
            };

        Ok(Self {
            engine,
            target,
            dialect,
            write_session,
            qualified_table,
            cols_clause,
            target_col_kinds,
            supports_tx,
            in_tx: false,
            rows_in_tx: 0,
            total_rows: 0,
            total_bytes: 0,
        })
    }

    async fn write_rows(
        &mut self,
        rows: &[Vec<ZqlbCell>],
        cancel: &CancellationToken,
    ) -> ZqlResult<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let multi_row = self.dialect.supports_multi_row_values();
        let insert_all = !multi_row && self.dialect.supports_insert_all();

        let mut batch: Vec<&[ZqlbCell]> = Vec::new();
        let mut batch_bytes = 0usize;

        for row in rows {
            if cancel.is_cancelled() {
                return Err(ZqlError::new(
                    499,
                    ErrorCode::SqlCancelled,
                    MigrationMsg::MigrationCancelled.text(),
                ));
            }
            let row_bytes: usize = row.iter().map(ZqlbCell::approx_bytes).sum();

            if insert_all && row_requires_single_insert(row) {
                if !batch.is_empty() {
                    self.flush_batch(&batch, batch_bytes, cancel).await?;
                    batch.clear();
                    batch_bytes = 0;
                }
                self.flush_batch(&[row.as_slice()], row_bytes, cancel)
                    .await?;
                continue;
            }

            let (max_rows_now, max_bytes_now) = if multi_row {
                (MAX_BATCH_ROWS, MAX_BATCH_BYTES)
            } else if insert_all {
                (ORACLE_INSERT_ALL_MAX_ROWS, ORACLE_INSERT_ALL_MAX_BYTES)
            } else {
                (1, MAX_BATCH_BYTES)
            };

            if !batch.is_empty()
                && (batch.len() >= max_rows_now || batch_bytes + row_bytes > max_bytes_now)
            {
                self.flush_batch(&batch, batch_bytes, cancel).await?;
                batch.clear();
                batch_bytes = 0;
            }
            batch.push(row.as_slice());
            batch_bytes += row_bytes;
        }

        if !batch.is_empty() {
            self.flush_batch(&batch, batch_bytes, cancel).await?;
        }
        Ok(())
    }

    async fn flush_batch(
        &mut self,
        batch: &[&[ZqlbCell]],
        batch_bytes: usize,
        cancel: &CancellationToken,
    ) -> ZqlResult<()> {
        if batch.is_empty() {
            return Ok(());
        }
        if cancel.is_cancelled() {
            return Err(ZqlError::new(
                499,
                ErrorCode::SqlCancelled,
                MigrationMsg::MigrationCancelled.text(),
            ));
        }
        self.engine.pools.ensure_current(self.target)?;
        let sql = build_insert_batch_sql(
            self.dialect.as_ref(),
            self.target.db_type,
            &self.qualified_table,
            &self.cols_clause,
            self.target_col_kinds,
            batch,
        )?;

        if self.supports_tx && !self.in_tx {
            self.write_session.session().begin_transaction().await?;
            self.in_tx = true;
            self.rows_in_tx = 0;
        }

        self.write_session
            .session()
            .execute_update(&sql, &[], 300, cancel.clone())
            .await?;

        self.rows_in_tx += batch.len() as u64;
        self.total_rows += batch.len() as u64;
        self.total_bytes += batch_bytes as u64;

        if self.supports_tx && self.in_tx && self.rows_in_tx >= MIGRATION_TX_COMMIT_ROWS {
            self.write_session.session().commit_transaction().await?;
            self.in_tx = false;
            self.rows_in_tx = 0;
        }
        Ok(())
    }

    async fn finish(mut self) -> ZqlResult<(u64, u64)> {
        if self.supports_tx && self.in_tx {
            self.write_session.session().commit_transaction().await?;
            self.in_tx = false;
            self.rows_in_tx = 0;
        }
        Ok((self.total_rows, self.total_bytes))
    }

    async fn rollback(mut self) {
        if self.supports_tx && self.in_tx {
            let _ = self.write_session.session().rollback_transaction().await;
            self.in_tx = false;
            self.rows_in_tx = 0;
        }
        self.write_session.mark_discard_if_pooled();
    }
}

pub(crate) fn row_requires_single_insert(row: &[ZqlbCell]) -> bool {
    row.iter().any(|cell| match cell {
        ZqlbCell::StreamBlob(_) | ZqlbCell::StreamClob(_) => true,
        ZqlbCell::Bytes(b) => b.len() > ORACLE_INSERT_ALL_MAX_RAW_BYTES,
        ZqlbCell::String(s)
        | ZqlbCell::Json(s)
        | ZqlbCell::Date(s)
        | ZqlbCell::Time(s)
        | ZqlbCell::DateTime(s)
        | ZqlbCell::Decimal(s) => s.len() > ORACLE_INSERT_ALL_MAX_CELL_BYTES,
        ZqlbCell::Null | ZqlbCell::Int64(_) | ZqlbCell::Double(_) | ZqlbCell::Bool(_) => false,
    })
}

pub(crate) fn build_insert_batch_sql(
    dialect: &dyn zql_dialects::DatabaseDialect,
    target_db: DbType,
    qualified_table: &str,
    cols_clause: &str,
    target_col_kinds: &[CanonicalTypeKind],
    batch: &[&[ZqlbCell]],
) -> ZqlResult<String> {
    let mut tuples = Vec::with_capacity(batch.len());
    for row in batch {
        let mut vals = Vec::with_capacity(row.len());
        for (col_idx, c) in row.iter().enumerate() {
            let target_kind = target_col_kinds.get(col_idx).copied();
            vals.push(format_cell_sql_literal(c, target_kind, dialect, target_db)?);
        }
        tuples.push(format!("({})", vals.join(", ")));
    }
    if !dialect.supports_multi_row_values() && dialect.supports_insert_all() && tuples.len() > 1 {
        let mut sql = String::with_capacity(tuples.len() * 64 + 32);
        sql.push_str("INSERT ALL\n");
        for tuple in &tuples {
            sql.push_str("  INTO ");
            sql.push_str(qualified_table);
            sql.push_str(" (");
            sql.push_str(cols_clause);
            sql.push_str(") VALUES ");
            sql.push_str(tuple);
            sql.push('\n');
        }
        sql.push_str("SELECT 1 FROM DUAL");
        Ok(sql)
    } else {
        Ok(format!(
            "INSERT INTO {qualified_table} ({cols_clause}) VALUES {}",
            tuples.join(", ")
        ))
    }
}

/// Identifies a single-column stable primary key suitable for deterministic Keyset Seek
/// pagination (`WHERE pk > last_pk ORDER BY pk ASC`), excluding lossy float/LOB/temporal types.
pub(crate) fn single_stable_pk_column(
    detail: Option<&ObjectDetail>,
) -> Option<(usize, &ColumnInfo)> {
    let d = detail?;
    let mut found: Option<(usize, &ColumnInfo)> = None;
    for (idx, col) in d.columns.iter().enumerate() {
        if col.primary_key {
            if found.is_some() {
                return None;
            }
            found = Some((idx, col));
        }
    }
    let (idx, col) = found?;
    let kind = normalize_type(&col.type_name).kind;
    let seekable = matches!(
        kind,
        CanonicalTypeKind::TinyInt
            | CanonicalTypeKind::SmallInt
            | CanonicalTypeKind::Int
            | CanonicalTypeKind::BigInt
            | CanonicalTypeKind::Decimal
            | CanonicalTypeKind::Char
            | CanonicalTypeKind::Varchar
            | CanonicalTypeKind::Uuid
    );
    seekable.then_some((idx, col))
}

/// Builds a zero-`OFFSET` Keyset Seek page query (`WHERE pk > last ORDER BY pk ASC`)
/// tailored for each dialect (Oracle `ROWNUM <= limit`, SQL Server `TOP limit`, standard `LIMIT`).
pub(crate) fn build_keyset_page_query(
    dialect: &dyn zql_dialects::DatabaseDialect,
    qualified_table: &str,
    pk_col: &ColumnInfo,
    last_pk: Option<&CellValue>,
    limit: usize,
) -> Option<String> {
    let quoted_pk = dialect.quote_identifier(&pk_col.name);
    let pk_kind = normalize_type(&pk_col.type_name).kind;
    let where_clause = match last_pk {
        None => String::new(),
        Some(CellValue::Int(n)) => format!(
            " WHERE {quoted_pk} > {}",
            dialect.literal(&CellValue::Int(*n))
        ),
        Some(CellValue::String(s)) => {
            if pk_kind == CanonicalTypeKind::Decimal && is_valid_sql_decimal(s) {
                format!(" WHERE {quoted_pk} > {}", s.trim())
            } else {
                format!(
                    " WHERE {quoted_pk} > {}",
                    dialect.literal(&CellValue::String(s.clone()))
                )
            }
        }
        Some(_) => return None,
    };

    let sql = match dialect.db_type() {
        DbType::Oracle | DbType::OceanBaseOracle => format!(
            "SELECT * FROM (SELECT * FROM {qualified_table}{where_clause} ORDER BY {quoted_pk} ASC) WHERE ROWNUM <= {limit}"
        ),
        DbType::SqlServer => format!(
            "SELECT TOP {limit} * FROM {qualified_table}{where_clause} ORDER BY {quoted_pk} ASC"
        ),
        _ => format!(
            "SELECT * FROM {qualified_table}{where_clause} ORDER BY {quoted_pk} ASC LIMIT {limit}"
        ),
    };
    Some(sql)
}

/// Strictly validates that a decimal string contains only a safe SQL numeric literal
/// (`[+-]?([0-9]+(\.[0-9]*)?|\.[0-9]+)([eE][+-]?[0-9]+)?`) to prevent SQL injection from tampered packages.
pub fn is_valid_sql_decimal(raw: &str) -> bool {
    let s = raw.trim();
    if s.is_empty() {
        return false;
    }
    let bytes = s.as_bytes();
    let mut i = 0;
    if bytes[i] == b'+' || bytes[i] == b'-' {
        i += 1;
        if i == bytes.len() {
            return false;
        }
    }
    let mut saw_digit = false;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        saw_digit = true;
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            saw_digit = true;
            i += 1;
        }
    }
    if !saw_digit {
        return false;
    }
    if i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
        i += 1;
        if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
            i += 1;
        }
        let mut exp_digit = false;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            exp_digit = true;
            i += 1;
        }
        if !exp_digit {
            return false;
        }
    }
    i == bytes.len()
}

fn target_column_canonical_kinds(tbl: &TableAssessment) -> Vec<CanonicalTypeKind> {
    tbl.column_mappings
        .iter()
        .map(|m| {
            let mapped = normalize_type(&m.target_type).kind;
            if mapped == CanonicalTypeKind::Unknown {
                m.canonical_kind
            } else {
                mapped
            }
        })
        .collect()
}

fn format_bool_literal(b: bool, target: DbType) -> String {
    match target {
        DbType::PostgreSql | DbType::H2 => if b { "TRUE" } else { "FALSE" }.to_string(),
        _ => if b { "1" } else { "0" }.to_string(),
    }
}

fn format_cell_sql_literal(
    cell: &ZqlbCell,
    target_kind: Option<CanonicalTypeKind>,
    dialect: &dyn zql_dialects::DatabaseDialect,
    target: DbType,
) -> ZqlResult<String> {
    if target_kind == Some(CanonicalTypeKind::Boolean) {
        match cell {
            ZqlbCell::Null => return Ok("NULL".to_string()),
            ZqlbCell::Bool(b) => return Ok(format_bool_literal(*b, target)),
            ZqlbCell::Int64(v) => return Ok(format_bool_literal(*v != 0, target)),
            ZqlbCell::String(s) => {
                let low = s.trim().to_ascii_lowercase();
                if matches!(low.as_str(), "1" | "true" | "t" | "yes") {
                    return Ok(format_bool_literal(true, target));
                } else if matches!(low.as_str(), "0" | "false" | "f" | "no") {
                    return Ok(format_bool_literal(false, target));
                }
            }
            _ => {}
        }
    }
    match cell {
        ZqlbCell::Null => Ok("NULL".to_string()),
        ZqlbCell::Int64(v) => Ok(dialect.script_literal(&CellValue::Int(*v))),
        ZqlbCell::Double(v) => {
            if v.is_finite() {
                Ok(dialect.script_literal(&CellValue::Float(*v)))
            } else {
                Ok("NULL".to_string())
            }
        }
        ZqlbCell::Decimal(s) => {
            let trimmed = s.trim();
            if !is_valid_sql_decimal(trimmed) {
                return Err(ZqlError::bad_request(i18n::format_invalid_decimal_literal(
                    trimmed,
                )));
            }
            Ok(trimmed.to_string())
        }
        ZqlbCell::Bool(b) => Ok(format_bool_literal(*b, target)),
        ZqlbCell::Date(s) | ZqlbCell::Time(s) | ZqlbCell::DateTime(s) => {
            Ok(dialect.script_temporal_literal(s))
        }
        ZqlbCell::String(s) | ZqlbCell::Json(s) | ZqlbCell::StreamClob(s) => {
            Ok(dialect.script_literal(&CellValue::from(s.as_str())))
        }
        ZqlbCell::Bytes(b) | ZqlbCell::StreamBlob(b) => {
            Ok(crate::format_script_binary_literal(dialect, target, b))
        }
    }
}

fn build_ordered_select_sql(
    dialect: &dyn zql_dialects::DatabaseDialect,
    qualified_table: &str,
    detail: Option<&ObjectDetail>,
) -> String {
    if let Some(d) = detail {
        let pks: Vec<String> = d
            .columns
            .iter()
            .filter(|c| c.primary_key)
            .map(|c| dialect.quote_identifier(&c.name))
            .collect();
        if !pks.is_empty() {
            return format!(
                "SELECT * FROM {qualified_table} ORDER BY {}",
                pks.join(", ")
            );
        }
    }
    format!("SELECT * FROM {qualified_table}")
}

/// Streaming O(1)-memory, order-independent SHA-256 multiset accumulator for L3_FULL_HASH verification.
/// Normalizes cross-dialect numeric/boolean/decimal representations (`Bool(true)` == `Int(1)`,
/// `"12.50"` == `Float(12.5)`, `Int(100)` == `"100.00"`) while preserving `NULL` vs `""` and
/// leading-zero code strings like `"007"`.
#[derive(Debug, Default, Clone)]
pub struct RowDigestAccumulator {
    count: u64,
    sum: [u64; 4],
    xor: [u64; 4],
}

impl RowDigestAccumulator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_row(&mut self, row: &[CellValue]) {
        self.add_row_with_binary_mask(row, &[]);
    }

    pub fn add_row_with_binary_mask(&mut self, row: &[CellValue], binary_cols: &[bool]) {
        self.add_row_with_binary_predicate(row, |idx| {
            binary_cols.get(idx).copied().unwrap_or(false)
        });
    }

    pub fn add_row_with_binary_predicate<F>(&mut self, row: &[CellValue], mut is_binary: F)
    where
        F: FnMut(usize) -> bool,
    {
        let mut h = Sha256::new();
        for (idx, cell) in row.iter().enumerate() {
            if is_binary(idx) {
                hash_canonical_binary_cell(&mut h, cell);
            } else {
                hash_canonical_cell(&mut h, cell);
            }
        }
        self.fold_row_digest(h.finalize());
    }

    pub fn add_zqlb_row(&mut self, row: &[ZqlbCell], _binary_cols: &[bool]) {
        let mut h = Sha256::new();
        for cell in row {
            match cell {
                ZqlbCell::Null => h.update(b"\x00\x1f"),
                ZqlbCell::Bytes(b) | ZqlbCell::StreamBlob(b) => hash_binary_bytes(&mut h, b),
                other => {
                    let cv = other.to_cell_value();
                    hash_canonical_cell(&mut h, &cv);
                }
            }
        }
        self.fold_row_digest(h.finalize());
    }

    fn fold_row_digest(&mut self, digest: impl AsRef<[u8]>) {
        self.count = self.count.wrapping_add(1);
        for (i, chunk) in digest.as_ref().as_chunks::<8>().0.iter().enumerate() {
            let word = u64::from_be_bytes(*chunk);
            self.sum[i] = self.sum[i].wrapping_add(word);
            self.xor[i] ^= word;
        }
    }

    pub fn finish(&self) -> String {
        let mut total = Sha256::new();
        total.update(self.count.to_be_bytes());
        for w in self.sum {
            total.update(w.to_be_bytes());
        }
        for w in self.xor {
            total.update(w.to_be_bytes());
        }
        total
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }
}

fn hash_binary_bytes(h: &mut Sha256, bytes: &[u8]) {
    h.update(b"\x04");
    h.update(bytes);
    h.update(b"\x1f");
}

fn hash_canonical_binary_cell(h: &mut Sha256, cell: &CellValue) {
    match cell {
        CellValue::Null => h.update(b"\x00\x1f"),
        CellValue::String(s) => {
            let bytes = package::decode_binary_string(s);
            hash_binary_bytes(h, &bytes);
        }
        other => hash_canonical_cell(h, other),
    }
}

fn hash_canonical_cell(h: &mut Sha256, cell: &CellValue) {
    match cell {
        CellValue::Null => h.update(b"\x00\x1f"),
        CellValue::Bool(b) => {
            h.update(if *b { b"\x011\x1f" } else { b"\x010\x1f" });
        }
        CellValue::Int(n) => {
            h.update(b"\x01");
            h.update(canonical_decimal_str(&n.to_string()).as_bytes());
            h.update(b"\x1f");
        }
        CellValue::Float(f) => {
            if f.is_finite() {
                h.update(b"\x01");
                h.update(canonical_decimal_str(&format!("{f}")).as_bytes());
                h.update(b"\x1f");
            } else {
                h.update(b"\x00\x1f");
            }
        }
        CellValue::String(s) => {
            let trimmed = s.trim();
            if is_valid_sql_decimal(trimmed) && !is_leading_zero_code(trimmed) {
                h.update(b"\x01");
                h.update(canonical_decimal_str(trimmed).as_bytes());
                h.update(b"\x1f");
            } else if let Some(canonical_ts) = canonical_temporal_str(trimmed) {
                h.update(b"\x03");
                h.update(canonical_ts.as_bytes());
                h.update(b"\x1f");
            } else {
                h.update(b"\x02");
                h.update(s.as_bytes());
                h.update(b"\x1f");
            }
        }
    }
}

/// Normalize cross-dialect SQL timestamp and time strings for L3_FULL_HASH comparison:
/// - `2026-02-03 04:05:06.000` == `2026-02-03 04:05:06` == `2026-02-03T04:05:06.000000`
/// - `2026-02-03 04:05:06.120` == `2026-02-03 04:05:06.12`
/// - `04:05:06.000` == `04:05:06`
/// - Offset timestamps (`Z`, `+00:00`, `+08:00`) are normalized to UTC with trimmed fractional zeros.
fn canonical_temporal_str(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    // 1. Time-only: HH:MM:SS(.frac)?
    if bytes.len() >= 8
        && bytes[2] == b':'
        && bytes[5] == b':'
        && bytes[0].is_ascii_digit()
        && bytes[1].is_ascii_digit()
        && bytes[3].is_ascii_digit()
        && bytes[4].is_ascii_digit()
        && bytes[6].is_ascii_digit()
        && bytes[7].is_ascii_digit()
    {
        let h: u32 = raw[0..2].parse().ok()?;
        let m: u32 = raw[3..5].parse().ok()?;
        let s: u32 = raw[6..8].parse().ok()?;
        if h > 23 || m > 59 || s > 60 {
            return None;
        }
        let rest = &raw[8..];
        if rest.is_empty() {
            return Some(raw.to_string());
        }
        let frac = rest.strip_prefix('.')?;
        if frac.is_empty() || frac.len() > 9 || !frac.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let frac_trimmed = frac.trim_end_matches('0');
        return if frac_trimmed.is_empty() {
            Some(raw[0..8].to_string())
        } else {
            Some(format!("{}.{}", &raw[0..8], frac_trimmed))
        };
    }

    // 2. Date + Time (+ optional .frac + optional tz): YYYY-MM-DD[ Tt]HH:MM:SS...
    if bytes.len() < 19
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !matches!(bytes[10], b' ' | b'T' | b't')
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let year: i32 = raw[0..4].parse().ok()?;
    let month: u32 = raw[5..7].parse().ok()?;
    let day: u32 = raw[8..10].parse().ok()?;
    let hour: u32 = raw[11..13].parse().ok()?;
    let min: u32 = raw[14..16].parse().ok()?;
    let sec: u32 = raw[17..19].parse().ok()?;
    let date = chrono::NaiveDate::from_ymd_opt(year, month, day)?;
    let _ = chrono::NaiveTime::from_hms_opt(hour, min, sec)?;

    let mut rest = &raw[19..];
    let mut frac_trimmed = "";
    let mut nanos: u32 = 0;
    if let Some(after_dot) = rest.strip_prefix('.') {
        let frac_len = after_dot.bytes().take_while(|b| b.is_ascii_digit()).count();
        if frac_len == 0 || frac_len > 9 {
            return None;
        }
        let frac = &after_dot[..frac_len];
        frac_trimmed = frac.trim_end_matches('0');
        let padded = format!("{frac:0<9}");
        nanos = padded.parse::<u32>().ok()?;
        rest = &after_dot[frac_len..];
    }

    if rest.is_empty() {
        let base = format!("{} {}", &raw[0..10], &raw[11..19]);
        return if frac_trimmed.is_empty() {
            Some(base)
        } else {
            Some(format!("{base}.{frac_trimmed}"))
        };
    }

    // Parse explicit timezone suffix: Z / z / ±HH / ±HHMM / ±HH:MM
    let offset_secs: i32 = if rest.eq_ignore_ascii_case("z") {
        0
    } else {
        let sign = match rest.as_bytes().first().copied() {
            Some(b'+') => 1,
            Some(b'-') => -1,
            _ => return None,
        };
        let tz_body = &rest[1..];
        let (tz_h, tz_m): (i32, i32) =
            if tz_body.len() == 2 && tz_body.bytes().all(|b| b.is_ascii_digit()) {
                (tz_body.parse().ok()?, 0)
            } else if tz_body.len() == 4 && tz_body.bytes().all(|b| b.is_ascii_digit()) {
                (tz_body[0..2].parse().ok()?, tz_body[2..4].parse().ok()?)
            } else if tz_body.len() == 5
                && tz_body.as_bytes()[2] == b':'
                && tz_body[0..2].bytes().all(|b| b.is_ascii_digit())
                && tz_body[3..5].bytes().all(|b| b.is_ascii_digit())
            {
                (tz_body[0..2].parse().ok()?, tz_body[3..5].parse().ok()?)
            } else {
                return None;
            };
        if tz_h > 23 || tz_m > 59 {
            return None;
        }
        sign * (tz_h * 3600 + tz_m * 60)
    };

    let offset = chrono::FixedOffset::east_opt(offset_secs)?;
    let ndt = date.and_time(chrono::NaiveTime::from_hms_nano_opt(hour, min, sec, nanos)?);
    let utc = offset
        .from_local_datetime(&ndt)
        .single()?
        .with_timezone(&Utc);
    let base = utc.format("%Y-%m-%d %H:%M:%S").to_string();
    let utc_nanos = utc.timestamp_subsec_nanos();
    if utc_nanos == 0 {
        Some(format!("{base}Z"))
    } else {
        let f = format!("{utc_nanos:09}");
        Some(format!("{base}.{}Z", f.trim_end_matches('0')))
    }
}

/// Detect code-like strings such as `"007"` or `"00"` that should remain strings rather than numbers.
fn is_leading_zero_code(s: &str) -> bool {
    let unsigned = s
        .strip_prefix('+')
        .or_else(|| s.strip_prefix('-'))
        .unwrap_or(s);
    unsigned.len() >= 2 && unsigned.starts_with('0') && unsigned.as_bytes()[1].is_ascii_digit()
}

/// Normalize a valid decimal string: trim `+`, trim trailing fractional zeros and trailing `.`, normalize `-0` -> `0`.
fn canonical_decimal_str(raw: &str) -> String {
    let s = raw.trim();
    // If scientific notation is present, fall back to f64 formatting when exact
    if s.contains('e') || s.contains('E') {
        if let Ok(v) = s.parse::<f64>()
            && v.is_finite()
        {
            return canonical_decimal_str(&format!("{v}"));
        }
        return s.to_ascii_lowercase();
    }
    let (neg, body) = if let Some(rest) = s.strip_prefix('-') {
        (true, rest)
    } else if let Some(rest) = s.strip_prefix('+') {
        (false, rest)
    } else {
        (false, s)
    };
    let (int_part, frac_part) = match body.split_once('.') {
        Some((i, f)) => (i, f.trim_end_matches('0')),
        None => (body, ""),
    };
    let int_clean = int_part.trim_start_matches('0');
    let int_final = if int_clean.is_empty() { "0" } else { int_clean };
    if int_final == "0" && frac_part.is_empty() {
        return "0".to_string();
    }
    let mut out = String::new();
    if neg {
        out.push('-');
    }
    out.push_str(int_final);
    if !frac_part.is_empty() {
        out.push('.');
        out.push_str(frac_part);
    }
    out
}

/// Deterministic, order-independent SHA-256 accumulator over canonicalized rows.
pub fn accumulate_rows_digest<R: zql_core::CellRowSource + ?Sized>(rows: &R) -> String {
    accumulate_rows_digest_with_binary_mask(rows, &[])
}

/// Deterministic, order-independent SHA-256 accumulator with explicit binary-column mask.
pub fn accumulate_rows_digest_with_binary_mask<R: zql_core::CellRowSource + ?Sized>(
    rows: &R,
    binary_cols: &[bool],
) -> String {
    let mut acc = RowDigestAccumulator::new();
    for i in 0..rows.row_len() {
        if let Some(row) = rows.row_at(i) {
            acc.add_row_with_binary_mask(row, binary_cols);
        }
    }
    acc.finish()
}

fn qualify_table_name(
    dialect: &dyn zql_dialects::DatabaseDialect,
    schema: Option<&str>,
    table: &str,
) -> String {
    dialect.qualified_name(schema, table)
}

fn sanitize_filename(raw: &str) -> String {
    raw.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn update_item_running_in_store(store: &Store, item_id: i64) -> ZqlResult<()> {
    let now = Utc::now().to_rfc3339();
    store.with_conn(|conn| {
        conn.execute(
            "UPDATE migration_item SET status = 'RUNNING', error_message = NULL, started_at = COALESCE(started_at, ?1) WHERE id = ?2",
            params![&now, item_id],
        )
        .map_err(sqlite_err)?;
        Ok(())
    })
}

fn update_item_status_in_store(
    store: &Store,
    item_id: i64,
    status: &str,
    rows: i64,
    bytes: i64,
    completed_parts: Option<i32>,
) -> ZqlResult<()> {
    let now = Utc::now().to_rfc3339();
    store.with_conn(|conn| {
        conn.execute(
            "UPDATE migration_item
             SET status = ?1, migrated_rows = ?2, migrated_bytes = ?3,
                 completed_parts = COALESCE(?4, completed_parts),
                 error_message = NULL, finished_at = ?5
             WHERE id = ?6",
            params![status, rows, bytes, completed_parts, &now, item_id],
        )
        .map_err(sqlite_err)?;
        Ok(())
    })
}

fn update_item_failed_in_store(store: &Store, item_id: i64, msg: &str) -> ZqlResult<()> {
    let now = Utc::now().to_rfc3339();
    store.with_conn(|conn| {
        conn.execute(
            "UPDATE migration_item SET status = 'FAILED', error_message = ?1, finished_at = ?2 WHERE id = ?3",
            params![msg, &now, item_id],
        )
        .map_err(sqlite_err)?;
        Ok(())
    })
}

fn map_job_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<MigrationJobRecord> {
    Ok(MigrationJobRecord {
        id: r.get(0)?,
        mode: r.get(1)?,
        source_kind: r.get(2)?,
        source_connection_id: r.get(3)?,
        source_artifact_id: r.get(4)?,
        source_db_type: r.get(5)?,
        source_schema: r.get(6)?,
        target_connection_id: r.get(7)?,
        target_db_type: r.get(8)?,
        target_schema: r.get(9)?,
        output_artifact_id: r.get(10)?,
        conflict_mode: r.get(11)?,
        options_json: r.get(12)?,
        assessment_json: r.get(13)?,
        snapshot_token: r.get(14)?,
        status: r.get(15)?,
        phase: r.get(16)?,
        total_items: r.get(17)?,
        completed_items: r.get(18)?,
        failed_items: r.get(19)?,
        total_rows: r.get(20)?,
        migrated_rows: r.get(21)?,
        migrated_bytes: r.get(22)?,
        verify_status: r.get(23)?,
        verify_report_json: r.get(24)?,
        actor: r.get(25)?,
        started_at: r.get(26)?,
        finished_at: r.get(27)?,
        created_at: r.get(28)?,
    })
}

fn map_item_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<MigrationItemRecord> {
    Ok(MigrationItemRecord {
        id: r.get(0)?,
        job_id: r.get(1)?,
        item_kind: r.get(2)?,
        source_name: r.get(3)?,
        target_name: r.get(4)?,
        table_id: r.get(5)?,
        execution_order: r.get(6)?,
        status: r.get(7)?,
        source_rows: r.get(8)?,
        migrated_rows: r.get(9)?,
        migrated_bytes: r.get(10)?,
        total_parts: r.get(11)?,
        completed_parts: r.get(12)?,
        checkpoint_json: r.get(13)?,
        ddl_json: r.get(14)?,
        warnings_json: r.get(15)?,
        verify_status: r.get(16)?,
        verify_detail_json: r.get(17)?,
        error_message: r.get(18)?,
        started_at: r.get(19)?,
        finished_at: r.get(20)?,
    })
}

fn map_artifact_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<MigrationArtifactRecord> {
    Ok(MigrationArtifactRecord {
        id: r.get(0)?,
        name: r.get(1)?,
        file_path: r.get(2)?,
        storage_profile_id: r.get(3)?,
        remote_path: r.get(4)?,
        file_size: r.get(5)?,
        checksum: r.get(6)?,
        source_db_type: r.get(7)?,
        source_version: r.get(8)?,
        source_schema: r.get(9)?,
        format_version: r.get(10)?,
        table_count: r.get(11)?,
        total_rows: r.get(12)?,
        total_bytes: r.get(13)?,
        manifest_json: r.get(14)?,
        owner_user_id: r.get(15)?,
        created_at: r.get(16)?,
        expires_at: r.get(17)?,
    })
}

fn sqlite_err(err: rusqlite::Error) -> ZqlError {
    ZqlError::new(
        500,
        ErrorCode::InternalError,
        i18n::format_metadata_sqlite_err(err),
    )
}

fn io_err(err: std::io::Error) -> ZqlError {
    ZqlError::new(
        500,
        ErrorCode::InternalError,
        i18n::format_migration_io_err(err),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use zql_dialects::DialectRegistry;

    #[test]
    fn f04_formats_mysql_tinyint1_boolean_for_postgresql_and_mysql() {
        let reg = DialectRegistry::new();
        let pg = reg.dialect_for(DbType::PostgreSql, "");
        let mysql = reg.dialect_for(DbType::MySql, "");

        // Source column TINYINT(1) read as Int(1)/Int(0) -> ZqlbCell::Bool
        let col_hint = ColumnInfo {
            name: "active".into(),
            type_name: "tinyint(1)".into(),
            column_size: None,
            decimal_digits: None,
            nullable: false,
            default_value: None,
            primary_key: false,
            auto_increment: false,
            remarks: None,
            extra: None,
            generated_expression: None,
        };
        assert_eq!(
            ZqlbCell::from_cell_value(&CellValue::Int(1), Some(&col_hint)),
            ZqlbCell::Bool(true)
        );
        assert_eq!(
            ZqlbCell::from_cell_value(&CellValue::Int(0), Some(&col_hint)),
            ZqlbCell::Bool(false)
        );

        // Even legacy ZqlbCell::Int64(1/0) converts to TRUE/FALSE when target column is Boolean on PG
        assert_eq!(
            format_cell_sql_literal(
                &ZqlbCell::Int64(1),
                Some(CanonicalTypeKind::Boolean),
                pg.as_ref(),
                DbType::PostgreSql,
            )
            .unwrap(),
            "TRUE"
        );
        assert_eq!(
            format_cell_sql_literal(
                &ZqlbCell::Int64(0),
                Some(CanonicalTypeKind::Boolean),
                pg.as_ref(),
                DbType::PostgreSql,
            )
            .unwrap(),
            "FALSE"
        );
        // Non-boolean Int64 remains numeric on PG
        assert_eq!(
            format_cell_sql_literal(
                &ZqlbCell::Int64(1),
                Some(CanonicalTypeKind::Int),
                pg.as_ref(),
                DbType::PostgreSql,
            )
            .unwrap(),
            "1"
        );
        // Target MySQL still receives 1/0
        assert_eq!(
            format_cell_sql_literal(
                &ZqlbCell::Bool(true),
                Some(CanonicalTypeKind::Boolean),
                mysql.as_ref(),
                DbType::MySql,
            )
            .unwrap(),
            "1"
        );
    }

    #[test]
    fn f07_l3_digest_normalizes_temporal_fractional_zeros_and_iso_t() {
        let mysql_rows = vec![vec![
            CellValue::Int(1),
            CellValue::String("2026-02-03 04:05:06.000".into()),
            CellValue::String("2026-02-03 04:05:06.120".into()),
            CellValue::String("04:05:06.000".into()),
            CellValue::String("2026-02-03T12:05:06.000+08:00".into()),
        ]];
        let pg_rows = vec![vec![
            CellValue::Int(1),
            CellValue::String("2026-02-03 04:05:06".into()),
            CellValue::String("2026-02-03T04:05:06.12".into()),
            CellValue::String("04:05:06".into()),
            CellValue::String("2026-02-03 04:05:06Z".into()),
        ]];
        assert_eq!(
            accumulate_rows_digest(&mysql_rows),
            accumulate_rows_digest(&pg_rows)
        );

        // Distinct non-zero milliseconds must still produce distinct digests
        let diff_rows = vec![vec![
            CellValue::Int(1),
            CellValue::String("2026-02-03 04:05:06.123".into()),
            CellValue::String("2026-02-03 04:05:06.12".into()),
            CellValue::String("04:05:06".into()),
            CellValue::String("2026-02-03 04:05:06Z".into()),
        ]];
        assert_ne!(
            accumulate_rows_digest(&mysql_rows),
            accumulate_rows_digest(&diff_rows)
        );
    }

    #[test]
    fn keyset_page_query_uses_where_seek_without_offset_across_dialects() {
        let reg = DialectRegistry::new();
        let pk_col = ColumnInfo {
            name: "id".into(),
            type_name: "BIGINT".into(),
            column_size: None,
            decimal_digits: None,
            nullable: false,
            default_value: None,
            primary_key: true,
            auto_increment: true,
            remarks: None,
            extra: None,
            generated_expression: None,
        };
        let detail = ObjectDetail {
            schema_name: Some("app".into()),
            name: "orders".into(),
            object_type: "TABLE".into(),
            columns: vec![
                pk_col.clone(),
                ColumnInfo {
                    name: "payload".into(),
                    type_name: "TEXT".into(),
                    column_size: None,
                    decimal_digits: None,
                    nullable: true,
                    default_value: None,
                    primary_key: false,
                    auto_increment: false,
                    remarks: None,
                    extra: None,
                    generated_expression: None,
                },
            ],
            indexes: vec![],
            foreign_keys: vec![],
            primary_keys: vec!["id".into()],
            incoming_foreign_keys: vec![],
            remarks: None,
            structure_version: String::new(),
        };
        let (idx, detected) = single_stable_pk_column(Some(&detail)).expect("single int PK");
        assert_eq!(idx, 0);
        assert_eq!(detected.name, "id");

        // Composite PK must NOT use single-column keyset seek
        let mut composite = detail.clone();
        composite.columns[1].primary_key = true;
        assert!(single_stable_pk_column(Some(&composite)).is_none());

        for db in [
            DbType::PostgreSql,
            DbType::MySql,
            DbType::SqlServer,
            DbType::Oracle,
            DbType::Dameng,
            DbType::Sqlite,
        ] {
            let dialect = reg.dialect_for(db, "");
            let qualified = dialect.qualified_name(Some("app"), "orders");
            let first =
                build_keyset_page_query(dialect.as_ref(), &qualified, &pk_col, None, 2000).unwrap();
            assert!(
                !first.contains("OFFSET"),
                "{db:?} first page should not use OFFSET: {first}"
            );
            assert!(
                first.contains("ORDER BY"),
                "{db:?} missing ORDER BY: {first}"
            );

            let next = build_keyset_page_query(
                dialect.as_ref(),
                &qualified,
                &pk_col,
                Some(&CellValue::Int(42_000)),
                2000,
            )
            .unwrap();
            assert!(
                !next.contains("OFFSET"),
                "{db:?} next page should not use OFFSET: {next}"
            );
            assert!(
                next.contains("> 42000"),
                "{db:?} missing keyset predicate: {next}"
            );
            if matches!(db, DbType::Oracle | DbType::OceanBaseOracle) {
                assert!(
                    next.contains("ROWNUM <= 2000"),
                    "Oracle must push ROWNUM: {next}"
                );
                assert!(
                    !next.contains("__ZQL_ROWNUM__"),
                    "Oracle keyset avoids helper col: {next}"
                );
            } else if db == DbType::SqlServer {
                assert!(
                    next.contains("SELECT TOP 2000"),
                    "MSSQL must use TOP: {next}"
                );
            } else {
                assert!(next.contains("LIMIT 2000"), "{db:?} must use LIMIT: {next}");
            }
        }
    }

    #[test]
    fn oracle_and_dameng_insert_all_batches_standard_rows_and_falls_back_on_large_lobs() {
        let reg = DialectRegistry::new();
        let kinds = [CanonicalTypeKind::Int, CanonicalTypeKind::Varchar];
        let r1 = vec![ZqlbCell::Int64(1), ZqlbCell::String("alpha".into())];
        let r2 = vec![ZqlbCell::Int64(2), ZqlbCell::String("beta".into())];
        let batch = vec![r1.as_slice(), r2.as_slice()];

        for db in [DbType::Oracle, DbType::OceanBaseOracle, DbType::Dameng] {
            let d = reg.dialect_for(db, "");
            assert!(!d.supports_multi_row_values());
            assert!(d.supports_insert_all());

            let multi_sql =
                build_insert_batch_sql(d.as_ref(), db, "\"T\"", "\"ID\", \"NAME\"", &kinds, &batch)
                    .unwrap();
            assert!(multi_sql.starts_with("INSERT ALL\n"), "{db:?}: {multi_sql}");
            assert!(
                multi_sql.ends_with("SELECT 1 FROM DUAL"),
                "{db:?}: {multi_sql}"
            );
            assert_eq!(multi_sql.matches("INTO \"T\"").count(), 2);

            // Single-row batch uses compact INSERT INTO instead of INSERT ALL
            let single_sql = build_insert_batch_sql(
                d.as_ref(),
                db,
                "\"T\"",
                "\"ID\", \"NAME\"",
                &kinds,
                &[r1.as_slice()],
            )
            .unwrap();
            assert!(single_sql.starts_with("INSERT INTO \"T\""));
        }

        // Standard multi-row dialect (PostgreSQL) still emits `VALUES (...), (...)`
        let pg = reg.dialect_for(DbType::PostgreSql, "");
        let pg_sql = build_insert_batch_sql(
            pg.as_ref(),
            DbType::PostgreSql,
            "\"t\"",
            "\"id\", \"name\"",
            &kinds,
            &batch,
        )
        .unwrap();
        assert_eq!(
            pg_sql,
            "INSERT INTO \"t\" (\"id\", \"name\") VALUES (1, 'alpha'), (2, 'beta')"
        );

        // Large LOB / raw / string cells trigger single-row fallback guard
        assert!(!row_requires_single_insert(&r1));
        assert!(row_requires_single_insert(&[
            ZqlbCell::Int64(3),
            ZqlbCell::StreamClob("huge clob".into()),
        ]));
        assert!(row_requires_single_insert(&[
            ZqlbCell::Int64(4),
            ZqlbCell::String("x".repeat(ORACLE_INSERT_ALL_MAX_CELL_BYTES + 1)),
        ]));
        assert!(row_requires_single_insert(&[
            ZqlbCell::Int64(5),
            ZqlbCell::Bytes(vec![0xAB; ORACLE_INSERT_ALL_MAX_RAW_BYTES + 1]),
        ]));
    }

    #[test]
    fn zqlpkg_single_pass_stream_part_rows_validates_multi_batch_and_rejects_tampered_part() {
        let dir = tempfile::tempdir().unwrap();
        let pkg_path = dir.path().join("stream_check.zqlpkg");
        let detail = ObjectDetail {
            schema_name: Some("main".into()),
            name: "events".into(),
            object_type: "TABLE".into(),
            columns: vec![
                ColumnInfo {
                    name: "id".into(),
                    type_name: "INTEGER".into(),
                    column_size: None,
                    decimal_digits: None,
                    nullable: false,
                    default_value: None,
                    primary_key: true,
                    auto_increment: false,
                    remarks: None,
                    extra: None,
                    generated_expression: None,
                },
                ColumnInfo {
                    name: "msg".into(),
                    type_name: "TEXT".into(),
                    column_size: None,
                    decimal_digits: None,
                    nullable: true,
                    default_value: None,
                    primary_key: false,
                    auto_increment: false,
                    remarks: None,
                    extra: None,
                    generated_expression: None,
                },
            ],
            indexes: vec![],
            foreign_keys: vec![],
            primary_keys: vec!["id".into()],
            incoming_foreign_keys: vec![],
            remarks: None,
            structure_version: String::new(),
        };

        let mut writer =
            ZqlPackageWriter::create(&pkg_path, DbType::Sqlite, None, Some("main".into())).unwrap();
        writer
            .write_schema(&PackageSchema {
                source_db_type: DbType::Sqlite,
                source_schema: Some("main".into()),
                tables: vec![detail],
            })
            .unwrap();
        let rows: Vec<Vec<ZqlbCell>> = (1..=35i64)
            .map(|i| vec![ZqlbCell::Int64(i), ZqlbCell::String(format!("evt-{i}"))])
            .collect();
        writer
            .write_table_rows(
                "t_0001",
                Some("main".into()),
                "events",
                &["id".into(), "msg".into()],
                &rows,
            )
            .unwrap();
        let manifest = writer.finish().unwrap();
        let part_path = manifest.parts[0].path.clone();

        // 1. Valid single-pass streaming reads exact batches + passes SHA-256 verification
        let mut reader = ZqlPackageReader::open(&pkg_path).unwrap();
        reader.verify_metadata_and_schema().unwrap();
        let mut batch_lens = Vec::new();
        let mut streamed_ids = Vec::new();
        let count = reader
            .stream_part_rows(&part_path, 10, |batch| {
                batch_lens.push(batch.len());
                for r in batch {
                    if let ZqlbCell::Int64(id) = r[0] {
                        streamed_ids.push(id);
                    }
                }
                Ok(())
            })
            .unwrap();
        assert_eq!(count, 35);
        assert_eq!(batch_lens, vec![10, 10, 10, 5]);
        assert_eq!(streamed_ids, (1..=35).collect::<Vec<_>>());

        // 2. Rewrite archive with valid ZIP CRC-32 but modified .zqlb payload (leaving
        // verify/checksums.json unchanged) -> single-pass stream_part_rows MUST catch SHA-256 mismatch
        let tampered_path = dir.path().join("tampered.zqlpkg");
        {
            use std::io::{Read, Write};
            let src_file = std::fs::File::open(&pkg_path).unwrap();
            let mut src_zip = zip::ZipArchive::new(src_file).unwrap();
            let dst_file = std::fs::File::create(&tampered_path).unwrap();
            let mut dst_zip = zip::ZipWriter::new(dst_file);
            for i in 0..src_zip.len() {
                let mut entry = src_zip.by_index(i).unwrap();
                let name = entry.name().to_string();
                let mut data = Vec::new();
                entry.read_to_end(&mut data).unwrap();
                if name == part_path {
                    let needle = b"evt-15";
                    let pos = data
                        .windows(needle.len())
                        .position(|w| w == needle)
                        .expect("zqlb row payload must exist");
                    data[pos] = b'X';
                }
                let opts = zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Stored);
                dst_zip.start_file(&name, opts).unwrap();
                dst_zip.write_all(&data).unwrap();
            }
            dst_zip.finish().unwrap();
        }

        let mut bad_reader = ZqlPackageReader::open(&tampered_path).unwrap();
        let err = bad_reader
            .stream_part_rows(&part_path, 10, |_batch| Ok(()))
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::BadRequest);
    }

    #[test]
    fn p2_12_cross_dialect_oracle_temporals_chunked_hextoraw_and_clickhouse_ddl() {
        let reg = DialectRegistry::default();
        let oracle = reg.dialect_for(DbType::Oracle, "");
        let ch = reg.dialect_for(DbType::ClickHouse, "");

        // Oracle Date / DateTime / TimestampTz literals
        assert_eq!(
            format_cell_sql_literal(
                &ZqlbCell::Date("2026-04-19".into()),
                None,
                oracle.as_ref(),
                DbType::Oracle,
            )
            .unwrap(),
            "TO_DATE('2026-04-19', 'YYYY-MM-DD')"
        );
        let dt_lit = format_cell_sql_literal(
            &ZqlbCell::DateTime("2026-04-19 10:20:30.123".into()),
            None,
            oracle.as_ref(),
            DbType::Oracle,
        )
        .unwrap();
        assert!(dt_lit.starts_with("TO_TIMESTAMP("), "got: {dt_lit}");

        // Oracle > 2000B HEXTORAW chunking
        let big = ZqlbCell::StreamBlob(vec![0xCD; 2_500]);
        let ora_bin = format_cell_sql_literal(&big, None, oracle.as_ref(), DbType::Oracle).unwrap();
        assert!(
            ora_bin.contains(" || "),
            "Oracle >2000B blob must split with ||"
        );
        assert!(ora_bin.starts_with("HEXTORAW('"));

        // ClickHouse binary literal uses unhex(...)
        let ch_bin = format_cell_sql_literal(
            &ZqlbCell::Bytes(vec![0x0A, 0xBC]),
            None,
            ch.as_ref(),
            DbType::ClickHouse,
        )
        .unwrap();
        assert_eq!(ch_bin, "unhex('0ABC')");

        // ClickHouse DDL generation: Nullable, ENGINE = MergeTree(), ORDER BY, no CREATE INDEX
        let detail = ObjectDetail {
            schema_name: Some("src".into()),
            name: "events".into(),
            object_type: "TABLE".into(),
            remarks: None,
            columns: vec![
                ColumnInfo {
                    name: "id".into(),
                    type_name: "BIGINT".into(),
                    column_size: None,
                    decimal_digits: None,
                    nullable: false,
                    primary_key: true,
                    auto_increment: false,
                    default_value: None,
                    extra: None,
                    generated_expression: None,
                    remarks: None,
                },
                ColumnInfo {
                    name: "note".into(),
                    type_name: "VARCHAR".into(),
                    column_size: Some(128),
                    decimal_digits: None,
                    nullable: true,
                    primary_key: false,
                    auto_increment: false,
                    default_value: None,
                    extra: None,
                    generated_expression: None,
                    remarks: None,
                },
            ],
            primary_keys: vec!["id".into()],
            indexes: vec![zql_core::IndexInfo {
                name: "idx_note".into(),
                unique: false,
                columns: vec!["note".into()],
                index_type: None,
                primary_key_backing: false,
                filter_condition: None,
                has_expressions: false,
                definition_sql: None,
            }],
            foreign_keys: vec![],
            incoming_foreign_keys: vec![],
            structure_version: String::new(),
        };
        let assess = build_table_assessment(
            &detail,
            DbType::PostgreSql,
            DbType::ClickHouse,
            "http://127.0.0.1:8123/default",
            Some("analytics"),
            &MigrationOptions::default(),
            &reg,
        );
        assert!(
            assess.target_create_ddl.contains("ENGINE = MergeTree()"),
            "ClickHouse DDL must declare MergeTree ENGINE: {}",
            assess.target_create_ddl
        );
        assert!(
            assess.target_create_ddl.contains("ORDER BY (`id`)"),
            "ClickHouse DDL must declare ORDER BY: {}",
            assess.target_create_ddl
        );
        assert!(
            assess.target_create_ddl.contains("Nullable("),
            "Nullable ClickHouse column must be wrapped in Nullable(...): {}",
            assess.target_create_ddl
        );
        assert!(
            assess.target_index_ddls.is_empty(),
            "ClickHouse must not emit standard CREATE INDEX statements"
        );
    }
}
