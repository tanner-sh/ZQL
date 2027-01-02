//! 纯 serde 数据库引擎 DTO 与纯逻辑函数（从 `zql-engine` 上提，保持序列化字段名 100% 不变）。

use crate::blocking_chain::BlockingAnalysis;
use crate::enums::{
    DbType, DialectCapabilities, DriverMode, ExportFormat, ImportConflictMode, SchemaObjectKind,
    SchemaObjectOperation, ScriptEofAction, ScriptTransactionMode,
};
use crate::error::{ZqlError, ZqlResult};
use crate::i18n::messages::format_json_import_parse_failed;
use crate::models::{
    CellValue, ColumnInfo, CompilationError, DatabaseSessionPage, RoutineParameterMeta, SqlResult,
    SshTunnelConfig, TableDesignRequest, TableQuery, redact_url_credentials,
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::HashMap;
use std::sync::Arc;

// ── Connection Test / Driver / Capability / Server Info ──────────────────────

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct TestConnectionRequest {
    pub db_type: DbType,
    pub jdbc_url: String,
    pub username: String,
    pub password: Option<String>,
    #[serde(default)]
    pub driver_mode: DriverMode,
    pub ssh: Option<SshTunnelConfig>,
}

impl std::fmt::Debug for TestConnectionRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TestConnectionRequest")
            .field("db_type", &self.db_type)
            .field("jdbc_url", &redact_url_credentials(&self.jdbc_url))
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .field("driver_mode", &self.driver_mode)
            .field("ssh", &self.ssh)
            .finish()
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseServerInfo {
    pub db_type: DbType,
    pub product_name: String,
    pub product_version: String,
    pub driver_name: String,
    pub current_namespace: Option<String>,
    pub current_user: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionTestResponse {
    pub ok: bool,
    pub elapsed_ms: u64,
    pub server_info: Option<DatabaseServerInfo>,
    pub message: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CapabilityReport {
    pub connection_id: i64,
    pub db_type: DbType,
    pub capabilities: DialectCapabilities,
    pub server_info: Option<DatabaseServerInfo>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DriverRuntimeSummary {
    pub jdbc_agent_ready: bool,
    pub installed_jdbc_jars: usize,
    pub installed_external_agents: usize,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RawObjectSummary {
    pub schema_name: Option<String>,
    pub name: String,
    pub object_type: String,
    pub remarks: Option<String>,
}

// ── Metadata ─────────────────────────────────────────────────────────────────

mod arc_vec_serde {
    use super::*;

    pub fn serialize<S, T>(val: &Arc<Vec<T>>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
        T: Serialize,
    {
        val.as_ref().serialize(serializer)
    }

    pub fn deserialize<'de, D, T>(deserializer: D) -> Result<Arc<Vec<T>>, D::Error>
    where
        D: Deserializer<'de>,
        T: Deserialize<'de>,
    {
        Vec::<T>::deserialize(deserializer).map(Arc::new)
    }
}

/// Complete cached metadata snapshot for a single `(connection_id, schema)`:
/// exposes zero-copy `Arc` slices shared across Resource Explorer, SQL autocomplete/diagnostics,
/// and object search without duplicating `VIEW`/`MATERIALIZED_VIEW` queries.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CompleteSchemaCatalog {
    pub schema_name: Option<String>,
    /// All tables/views (and materialized views where natively returned) from `objects_cache`.
    #[serde(with = "arc_vec_serde")]
    pub objects: Arc<Vec<RawObjectSummary>>,
    /// All supported non-table schema objects (`VIEW`, `MATERIALIZED_VIEW`, `SEQUENCE`,
    /// `TRIGGER`, `PROCEDURE`, `FUNCTION`) from `schema_objects_cache`.
    #[serde(with = "arc_vec_serde")]
    pub schema_objects: Arc<Vec<SchemaObjectSummary>>,
}

impl CompleteSchemaCatalog {
    /// Iterate over base `TABLE` entries in [`Self::objects`].
    pub fn tables(&self) -> impl Iterator<Item = &RawObjectSummary> {
        self.objects
            .iter()
            .filter(|o| o.object_type.eq_ignore_ascii_case("TABLE"))
    }

    pub fn is_empty(&self) -> bool {
        self.objects.is_empty() && self.schema_objects.is_empty()
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ObjectPage {
    pub schema_name: Option<String>,
    pub items: Vec<RawObjectSummary>,
    pub total: usize,
    pub page: usize,
    pub page_size: usize,
    pub has_more: bool,
    pub loaded_keyword: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ObjectSearchHit {
    pub kind: String,
    pub schema_name: Option<String>,
    pub name: String,
    pub remarks: Option<String>,
}

/// Paginated object search result carrying exact `limit + 1` truncation detection.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ObjectSearchResult {
    pub items: Vec<ObjectSearchHit>,
    pub truncated: bool,
    pub total_matched: usize,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CompletionCatalog {
    pub schema_name: String,
    pub names: Vec<String>,
    pub has_more: bool,
    pub loaded_keyword: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MySqlTableProperties {
    pub engine: Option<String>,
    pub charset: Option<String>,
    pub collation: Option<String>,
    pub auto_increment: Option<i64>,
    pub table_comment: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct OracleTablePartition {
    pub partition_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partition_position: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tablespace_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub high_value: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub num_rows: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compression: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct OracleTableStorage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    #[serde(default)]
    pub table_name: String,
    pub tablespace_name: Option<String>,
    pub partitioned: bool,
    #[serde(default)]
    pub temporary: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compression: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pct_free: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_extent: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_extent: Option<i64>,
    pub num_rows: Option<i64>,
    pub blocks: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partitioning_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subpartitioning_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partition_count: Option<i64>,
    #[serde(default)]
    pub partitions: Vec<OracleTablePartition>,
}

// ── Connection Pools ─────────────────────────────────────────────────────────

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionPoolStats {
    pub connection_id: i64,
    pub connection_name: String,
    pub db_type: DbType,
    pub active: usize,
    pub idle: usize,
    pub total: usize,
    pub waiting: usize,
    pub max_pool_size: usize,
    pub ssh_active: bool,
    pub last_used_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionPoolOverview {
    pub max_pools: usize,
    pub active_pools: usize,
    pub maximum_pool_size: usize,
    pub pools: Vec<ConnectionPoolStats>,
}

// ── SQL Execution & Manual Transactions ──────────────────────────────────────

pub const DEFAULT_SQL_MAX_ROWS: usize = 500;
pub const HARD_SQL_MAX_ROWS: usize = 10_000;
pub const DEFAULT_SQL_TIMEOUT_SECS: u64 = 60;
pub const MAX_SCRIPT_STATEMENTS: usize = 500;
pub const MANUAL_TX_IDLE_TIMEOUT_SECS: i64 = 300; // 5 minutes
pub const MANUAL_TX_REAP_INTERVAL_SECS: u64 = 60; // background periodic reaper interval

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct SqlExecuteRequest {
    pub connection_id: i64,
    pub schema_name: Option<String>,
    pub sql: String,
    pub execution_id: Option<String>,
    pub max_rows: Option<usize>,
    pub timeout_secs: Option<u64>,
    pub params: Option<HashMap<String, CellValue>>,
    pub production_confirmation: Option<String>,
    #[serde(default)]
    pub unscoped_mutation_confirmed: bool,
    pub actor: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct SqlScriptRequest {
    pub connection_id: i64,
    pub schema_name: Option<String>,
    pub script: String,
    pub delimiter: Option<String>,
    pub execution_id: Option<String>,
    pub max_rows: Option<usize>,
    pub timeout_secs: Option<u64>,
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
pub struct SqlStatementResult {
    pub index: usize,
    pub sql: String,
    pub start_line: usize,
    pub end_line: usize,
    pub status: String,
    pub result: Option<SqlResult>,
    pub error: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SqlScriptResponse {
    pub status: String,
    pub elapsed_ms: u64,
    pub executed_count: usize,
    pub results: Vec<SqlStatementResult>,
    pub metadata_changed: bool,
    pub transaction_outcome: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SqlPageRequest {
    pub connection_id: i64,
    pub schema_name: Option<String>,
    pub sql: String,
    pub offset: usize,
    pub page_size: usize,
    #[serde(default)]
    pub query: TableQuery,
    pub params: Option<HashMap<String, CellValue>>,
    pub execution_id: Option<String>,
    pub production_confirmation: Option<String>,
    pub actor: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ExplainInsight {
    pub severity: String, // info | warning | danger
    pub title: String,
    pub detail: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ExplainResponse {
    pub result: SqlResult,
    pub insights: Vec<ExplainInsight>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SqlTransactionInfo {
    pub id: String,
    pub connection_id: i64,
    pub schema_name: Option<String>,
    pub actor: String,
    pub started_at: String,
    pub last_used_at: String,
    pub statement_count: usize,
    pub idle_timeout_seconds: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SqlTransactionScriptResponse {
    pub transaction: SqlTransactionInfo,
    pub status: String,
    pub elapsed_ms: u64,
    pub executed_count: usize,
    pub results: Vec<SqlStatementResult>,
    pub metadata_changed: bool,
}

// ── Table Data Browse / Edit / Export ────────────────────────────────────────

pub const MAX_DATA_COMMIT_CHANGES: usize = 1000;

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct TableDataRequest {
    pub connection_id: i64,
    pub schema_name: Option<String>,
    pub table_name: String,
    pub page_size: Option<usize>,
    pub cursor: Option<String>,
    pub offset: Option<usize>,
    #[serde(default)]
    pub query: TableQuery,
    pub actor: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct RowUpdateChange {
    pub row_locator: String,
    /// Original cell values read by UI for optimistic concurrency verification.
    pub original_values: HashMap<String, CellValue>,
    /// Modified column values.
    pub updates: HashMap<String, CellValue>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct RowDeleteChange {
    pub row_locator: String,
    pub original_values: HashMap<String, CellValue>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct DataChangeBatch {
    pub connection_id: i64,
    pub schema_name: Option<String>,
    pub table_name: String,
    #[serde(default)]
    pub inserts: Vec<HashMap<String, CellValue>>,
    #[serde(default)]
    pub updates: Vec<RowUpdateChange>,
    #[serde(default)]
    pub deletes: Vec<RowDeleteChange>,
    pub production_confirmation: Option<String>,
    pub actor: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DataPreviewResponse {
    pub statements: Vec<String>,
    pub insert_count: usize,
    pub update_count: usize,
    pub delete_count: usize,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DataCommitResponse {
    pub inserted: usize,
    pub updated: usize,
    pub deleted: usize,
    pub elapsed_ms: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ExportArtifact {
    pub file_name: String,
    pub content_type: String,
    pub bytes: Vec<u8>,
    pub row_count: usize,
    pub truncated: bool,
    pub row_limit: Option<usize>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct TableExportRequest {
    pub connection_id: i64,
    pub schema_name: Option<String>,
    pub table_name: String,
    pub format: ExportFormat,
    #[serde(default)]
    pub query: TableQuery,
    #[serde(default)]
    pub csv_bom: bool,
    pub max_rows: Option<usize>,
    pub production_confirmation: Option<String>,
    pub actor: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct QueryExportRequest {
    pub connection_id: i64,
    pub schema_name: Option<String>,
    pub sql: String,
    pub format: ExportFormat,
    pub target_table: Option<String>,
    #[serde(default)]
    pub csv_bom: bool,
    pub max_rows: Option<usize>,
    pub production_confirmation: Option<String>,
    pub actor: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FileExportSummary {
    pub row_count: usize,
    pub byte_len: u64,
    pub truncated: bool,
    pub row_limit: Option<usize>,
}

/// Returns `true` when column metadata indicates a computed / generated column (VIRTUAL or STORED)
/// that cannot be directly inserted or updated. Explicitly excludes `IDENTITY` and MySQL 8
/// `DEFAULT_GENERATED` columns which are normal editable columns.
pub fn is_generated_column(col: &ColumnInfo) -> bool {
    let Some(extra) = col.extra.as_deref() else {
        return false;
    };
    let upper = extra.trim().to_ascii_uppercase();
    if upper.contains("IDENTITY") {
        return false;
    }
    upper.contains("VIRTUAL GENERATED")
        || upper.contains("STORED GENERATED")
        || upper.contains("PERSISTENT GENERATED")
        || upper.contains("GENERATED ALWAYS AS STORED")
        || upper.contains("GENERATED ALWAYS AS VIRTUAL")
        || upper == "VIRTUAL"
        || upper == "STORED"
        || upper.contains("COMPUTED")
}

// ── Data Import ──────────────────────────────────────────────────────────────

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

// ── Table Design / Lifecycle / Schema Objects / Routines / Sessions ──────────

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TableDesignResponse {
    pub statements: Vec<String>,
    pub executed: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub enum TableLifecycleAction {
    Create {
        design: TableDesignRequest,
    },
    Rename {
        schema_name: Option<String>,
        table_name: String,
        new_table_name: String,
    },
    Drop {
        schema_name: Option<String>,
        table_name: String,
    },
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct MySqlTablePropertiesChange {
    pub schema_name: Option<String>,
    pub table_name: String,
    pub engine: Option<String>,
    pub charset: Option<String>,
    pub collation: Option<String>,
    pub auto_increment: Option<i64>,
    pub table_comment: Option<String>,
    pub production_confirmation: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SchemaObjectSummary {
    pub kind: SchemaObjectKind,
    pub schema_name: Option<String>,
    pub name: String,
    pub status: String,
    pub object_key: String,
    /// Optional object subtype / parent table name (for triggers, column 4 of `list_sql`).
    /// Always serialized explicitly (including `null`) for MCP and REST contract uniformity.
    #[serde(default)]
    pub subtype: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SchemaObjectDetail {
    pub kind: SchemaObjectKind,
    pub schema_name: Option<String>,
    pub name: String,
    pub source: String,
    pub compilation_errors: Vec<CompilationError>,
    pub dependencies: Vec<String>,
    #[serde(default)]
    pub parameters: Vec<RoutineParameterMeta>,
    #[serde(default)]
    pub operations: Vec<SchemaObjectOperation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_table: Option<String>,
}

/// Compute the deterministic optimistic-concurrency `structureVersion` fingerprint for a schema
/// object's source DDL, matching `zql-server`'s `sha256(json!(source).to_string())` contract.
pub fn schema_object_structure_version(source: &str) -> String {
    let encoded = serde_json::to_string(source).unwrap_or_default();
    crate::dto::sha256_hex(encoded.as_bytes())
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SchemaObjectLifecycleRequest {
    pub kind: SchemaObjectKind,
    pub operation: SchemaObjectOperation,
    pub schema_name: Option<String>,
    pub name: String,
    pub ddl: Option<String>,
    pub production_confirmation: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SchemaObjectLifecycleResponse {
    pub statements: Vec<String>,
    pub executed: bool,
    pub compilation_errors: Vec<CompilationError>,
}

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
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SessionOverview {
    pub page: DatabaseSessionPage,
    pub blocking: BlockingAnalysis,
}
