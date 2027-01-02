//! 纯 serde 运维、备份恢复、对比、迁移与后台任务 DTO（从 `zql-ops` 上提，保持序列化字段名 100% 不变）。

use crate::dto::store::{
    MigrationArtifactRecord, MigrationItemRecord, MigrationJobRecord, SqlCommandJobRecord,
    SqlCommandLogRecord, SqlFileExecutionRecord,
};
use crate::enums::{
    CanonicalTypeKind, DbType, ExportFormat, ImportConflictMode, MigrationConflictMode,
    ScriptEofAction, ScriptTransactionMode,
};
use crate::models::{AuditLogEntry, CellValue};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::str::FromStr;

// ── Background Coordinator & Real-Time Events ────────────────────────────────

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum OperationKind {
    Backup,
    Restore,
    SqlFile,
    CommandWindow,
    ScheduledQuery,
    DataTransfer,
    Migration,
    DriverInstall,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ActiveOperationItem {
    pub id: String,
    pub kind: OperationKind,
    pub connection_id: Option<i64>,
    pub title: String,
    pub status: String,
    pub phase: Option<String>,
    pub progress_current: u64,
    pub progress_total: u64,
    pub started_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ActiveOperationsSnapshot {
    pub total: usize,
    pub backups: usize,
    pub restores: usize,
    pub sql_files: usize,
    pub scheduled_queries: usize,
    pub migrations: usize,
    pub items: Vec<ActiveOperationItem>,
}

impl ActiveOperationsSnapshot {
    pub fn from_items(items: Vec<ActiveOperationItem>) -> Self {
        let mut snap = ActiveOperationsSnapshot {
            total: items.len(),
            ..Default::default()
        };
        for it in &items {
            match it.kind {
                OperationKind::Backup => snap.backups += 1,
                OperationKind::Restore => snap.restores += 1,
                OperationKind::SqlFile
                | OperationKind::CommandWindow
                | OperationKind::DataTransfer => snap.sql_files += 1,
                OperationKind::ScheduledQuery => snap.scheduled_queries += 1,
                OperationKind::Migration => snap.migrations += 1,
                OperationKind::DriverInstall => {}
            }
        }
        snap.items = items;
        snap
    }
}

/// Real-time backend events pushed to GPUI desktop UI and SSE clients.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "type", content = "payload", rename_all = "SCREAMING_SNAKE_CASE")]
pub enum BackendEvent {
    OperationsChanged(ActiveOperationsSnapshot),
    CommandLogAppended {
        job_id: i64,
        statement_index: i64,
        status: String,
        message: Option<String>,
    },
    MigrationProgress {
        job_id: i64,
        phase: String,
        completed_items: i64,
        total_items: i64,
        migrated_rows: i64,
    },
}

// ── Native Tools ─────────────────────────────────────────────────────────────

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum NativeToolKind {
    Mysqldump,
    Mysql,
    PgDump,
    PgRestore,
    OracleExp,
    OracleImp,
}

impl NativeToolKind {
    pub const ALL: &'static [NativeToolKind] = &[
        Self::Mysqldump,
        Self::Mysql,
        Self::PgDump,
        Self::PgRestore,
        Self::OracleExp,
        Self::OracleImp,
    ];

    pub fn display_name(&self) -> &'static str {
        match self {
            Self::Mysqldump => "MySQL/MariaDB mysqldump",
            Self::Mysql => "MySQL/MariaDB mysql",
            Self::PgDump => "PostgreSQL pg_dump",
            Self::PgRestore => "PostgreSQL pg_restore",
            Self::OracleExp => "Oracle exp",
            Self::OracleImp => "Oracle imp",
        }
    }

    pub fn file_names(&self) -> &'static [&'static str] {
        match self {
            Self::Mysqldump => &["mysqldump", "mariadb-dump"],
            Self::Mysql => &["mysql", "mariadb"],
            Self::PgDump => &["pg_dump"],
            Self::PgRestore => &["pg_restore"],
            Self::OracleExp => &["exp"],
            Self::OracleImp => &["imp"],
        }
    }

    pub fn probe_arg(&self) -> &'static str {
        match self {
            Self::OracleExp | Self::OracleImp => "help=y",
            _ => "--version",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NativeToolStatus {
    pub tool: NativeToolKind,
    pub display_name: String,
    pub available: bool,
    pub resolved_path: Option<String>,
    pub version: Option<String>,
    pub source: String,
    pub message: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct NativeToolsResponse {
    pub detected_at: String,
    pub tools: Vec<NativeToolStatus>,
}

// ── Backup / Restore / Scheduled Queries ─────────────────────────────────────

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BackupVerificationResponse {
    pub history_id: i64,
    pub valid: bool,
    pub expected_size: Option<i64>,
    pub actual_size: u64,
    pub expected_checksum: Option<String>,
    pub actual_checksum: String,
    pub tail_hint: Option<String>,
    pub message: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CronPreviewResponse {
    pub cron: String,
    pub zone_id: String,
    pub next_runs: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct RestorePreflightResponse {
    pub valid: bool,
    pub plan_token: String,
    pub file_format: String,
    pub source_db_type: Option<String>,
    pub target_db_type: String,
    pub statement_count: usize,
    pub ddl_commits_implicitly: bool,
    pub warnings: Vec<String>,
    #[serde(default)]
    pub target_tables: Vec<String>,
    #[serde(default)]
    pub conflicting_tables: Vec<String>,
    #[serde(default)]
    pub requires_native_tool: bool,
    #[serde(default)]
    pub native_tool: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct RestoreStartRequest {
    pub source_kind: String, // UPLOAD | BACKUP_HISTORY
    pub source_id: i64,
    pub source_name: String,
    pub source_file_path: String,
    pub target_connection_id: i64,
    pub conflict_mode: String,
    pub namespace_mapping: Option<String>,
    pub production_confirmation: Option<String>,
    pub actor: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct RestoreNativeOptions {
    pub file_format: Option<String>,
    pub tool_path: Option<String>,
    pub extra_args: Option<String>,
    pub native_connect_name: Option<String>,
    pub schema_name: Option<String>,
    #[serde(default)]
    pub use_native_tool: bool,
}

/// Pure restore file format detection from filename + optional leading magic bytes (usable on both native and `wasm32`).
pub fn detect_restore_format_from_bytes(
    file_name: &str,
    header_bytes: &[u8],
    explicit_format: Option<&str>,
) -> String {
    if let Some(fmt) = explicit_format.map(str::trim).filter(|s| !s.is_empty()) {
        return match fmt.to_ascii_uppercase().as_str() {
            "PG_DUMP" | "PG_CUSTOM" | "CUSTOM" | "DUMP" => "PG_DUMP".into(),
            "ORACLE_DMP" | "ORACLE_IMP" | "DMP" => "ORACLE_DMP".into(),
            "MYSQL" | "MYSQL_SQL" => "MYSQL".into(),
            _ => "SQL".into(),
        };
    }
    let ext = Path::new(file_name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if ext == "dump" || header_bytes.starts_with(b"PGDMP") {
        return "PG_DUMP".into();
    }
    if ext == "dmp" {
        return "ORACLE_DMP".into();
    }
    "SQL".into()
}

/// Detect restore file format from path (peeking `PGDMP` magic header on native targets).
pub fn detect_restore_file_format(path: &Path, explicit_format: Option<&str>) -> String {
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    #[cfg(not(target_family = "wasm"))]
    let header = read_file_magic::<5>(path);
    #[cfg(target_family = "wasm")]
    let header: Vec<u8> = Vec::new();
    detect_restore_format_from_bytes(file_name, &header, explicit_format)
}

#[cfg(not(target_family = "wasm"))]
fn read_file_magic<const N: usize>(path: &Path) -> Vec<u8> {
    use std::io::Read as _;
    let Ok(mut f) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let mut buf = [0u8; N];
    if f.read_exact(&mut buf).is_ok() {
        buf.to_vec()
    } else {
        Vec::new()
    }
}

fn default_export_format() -> ExportFormat {
    ExportFormat::Csv
}

fn deserialize_export_format<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<ExportFormat, D::Error> {
    let value = Option::<String>::deserialize(d)?.unwrap_or_else(|| "csv".into());
    ExportFormat::from_str(&value).map_err(serde::de::Error::custom)
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledQueryCreateRequest {
    pub connection_id: i64,
    pub name: String,
    #[serde(alias = "sql")]
    pub sql_text: String,
    #[serde(
        default = "default_export_format",
        deserialize_with = "deserialize_export_format"
    )]
    pub export_format: ExportFormat,
    pub cron: String,
    pub schedule_zone: Option<String>,
    pub enabled: bool,
    pub production_confirmation: Option<String>,
    pub actor: Option<String>,
}

// ── Diff / Snapshots / Schema Export / Data Search / Data Transfer ───────────

pub const DATA_DIFF_MAX_DIFFERENCES: usize = 2_000;

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SchemaDiffRequest {
    pub source_connection_id: i64,
    pub source_schema: Option<String>,
    pub target_connection_id: i64,
    pub target_schema: Option<String>,
    pub actor: Option<String>,
}

/// Optional extensions for schema diff without breaking existing `SchemaDiffRequest` struct literals.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct SchemaDiffOptions {
    /// Emit `DROP TABLE` statements for tables only present in target (defaults to `false` for safety).
    #[serde(default)]
    pub include_drops: bool,
    /// Optional case-insensitive subset of table names to compare.
    #[serde(default)]
    pub tables: Option<Vec<String>>,
}

/// Combined JSON-friendly request carrying both `SchemaDiffRequest` and `SchemaDiffOptions`.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SchemaDiffCompareRequest {
    #[serde(flatten)]
    pub base: SchemaDiffRequest,
    #[serde(flatten)]
    pub options: SchemaDiffOptions,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TableDiffItem {
    pub table_name: String,
    /// `ADDED` (only in source), `REMOVED` (only in target), `MODIFIED`, `IDENTICAL`
    pub status: String,
    pub column_diffs: Vec<String>,
    pub index_diffs: Vec<String>,
    pub ddl_statements: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SchemaDiffResponse {
    pub added_tables: usize,
    pub removed_tables: usize,
    pub modified_tables: usize,
    pub identical_tables: usize,
    pub items: Vec<TableDiffItem>,
    pub migration_script: String,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DataDiffRequest {
    pub source_connection_id: i64,
    pub source_schema: Option<String>,
    pub source_table: String,
    pub target_connection_id: i64,
    pub target_schema: Option<String>,
    pub target_table: String,
    #[serde(default)]
    #[serde(alias = "includeDeletes")]
    pub include_delete: bool, // default false!
    pub max_rows: Option<usize>,
    pub actor: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DataDiffRowChange {
    pub key: Vec<(String, CellValue)>,
    pub kind: String, // SOURCE_ONLY | TARGET_ONLY | MODIFIED
    pub source_values: Option<HashMap<String, CellValue>>,
    pub target_values: Option<HashMap<String, CellValue>>,
    pub changed_columns: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DataDiffResponse {
    pub key_columns: Vec<String>,
    pub compared_columns: Vec<String>,
    pub skipped_columns: Vec<String>,
    pub warnings: Vec<String>,
    pub source_only_count: usize,
    pub target_only_count: usize,
    pub modified_count: usize,
    pub identical_count: usize,
    pub changes: Vec<DataDiffRowChange>,
    pub sync_script: String,
    #[serde(default)]
    pub truncated: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SchemaDriftResponse {
    pub baseline_id: i64,
    pub captured_at: String,
    pub diff: SchemaDiffResponse,
    pub warnings: Vec<String>,
    pub audit_events: Vec<AuditLogEntry>,
    pub audit_notice: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SchemaExportItem {
    pub order: usize,
    pub kind: String,
    pub name: String,
    pub depends_on: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SchemaExportResponse {
    pub schema_name: Option<String>,
    pub script: String,
    pub items: Vec<SchemaExportItem>,
    pub cycles: Vec<Vec<String>>,
    pub warnings: Vec<String>,
    pub failed: usize,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DataSearchRequest {
    pub connection_id: i64,
    pub schema_name: Option<String>,
    pub keyword: String,
    pub max_tables: Option<usize>,
    #[serde(alias = "rowsPerTable")]
    pub max_rows_per_table: Option<usize>,
    #[serde(alias = "budgetSeconds")]
    pub time_budget_secs: Option<u64>,
    pub production_confirmation: Option<String>,
    pub actor: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DataSearchTableHit {
    pub table_name: String,
    pub matched_columns: Vec<String>,
    pub sample_rows: Vec<Vec<CellValue>>,
    pub columns: Vec<String>,
    pub truncated_rows: bool,
    /// Ready-to-run SELECT statement users can open directly in SQL Workbench.
    pub drill_down_sql: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DataSearchResponse {
    pub keyword: String,
    pub scanned_tables: usize,
    pub total_tables: usize,
    /// `false` whenever any of the 3 hard limits (table cap, row sample cap, time budget) was reached.
    pub complete: bool,
    pub stop_reason: Option<String>,
    pub warnings: Vec<String>,
    pub hits: Vec<DataSearchTableHit>,
    pub elapsed_ms: u64,
}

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

// ── Migration Engine DTOs ────────────────────────────────────────────────────

pub const DEFAULT_MIGRATION_CONCURRENCY: usize = 4;
pub const MAX_MIGRATION_CONCURRENCY: usize = 8;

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

// ── SQL File Executions & Command Window ─────────────────────────────────────

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SqlFileSubmitRequest {
    pub schema_name: Option<String>,
    pub connection_id: i64,
    pub file_name: String,
    pub file_path: String,
    pub delimiter: Option<String>,
    #[serde(default)]
    pub transaction_mode: ScriptTransactionMode,
    #[serde(default)]
    pub end_of_file_action: ScriptEofAction,
    pub production_confirmation: Option<String>,
    #[serde(default)]
    pub unscoped_mutation_confirmed: bool,
    pub actor: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CommandWindowRequest {
    pub connection_id: i64,
    pub script: String,
    pub delimiter: Option<String>,
    /// `STOP` (default) or `CONTINUE`.
    pub on_error: String,
    pub production_confirmation: Option<String>,
    #[serde(default)]
    pub unscoped_mutation_confirmed: bool,
    pub actor: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CommandWindowView {
    pub execution: SqlFileExecutionRecord,
    pub job: SqlCommandJobRecord,
    pub logs: Vec<SqlCommandLogRecord>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StagingCleanupReport {
    pub removed_part_files: usize,
    pub removed_restore_uploads: usize,
    pub removed_restore_cache: usize,
    pub removed_failed_staging: usize,
    pub total_removed: usize,
    #[serde(default)]
    pub pruned_sql_history_rows: usize,
    #[serde(default)]
    pub pruned_command_log_rows: usize,
}
