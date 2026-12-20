use crate::enums::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;

pub const PASSWORD_MASK: &str = "******";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SshTunnelConfig {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth_mode: SshAuthMode,
    pub password: Option<String>,
    pub private_key: Option<String>,
    pub passphrase: Option<String>,
    pub server_fingerprint: Option<String>,
    pub skip_host_key_check: bool,
}

impl Default for SshTunnelConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            host: String::new(),
            port: 22,
            username: String::new(),
            auth_mode: SshAuthMode::Password,
            password: None,
            private_key: None,
            passphrase: None,
            server_fingerprint: None,
            skip_host_key_check: false,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct SshTunnelSummary {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth_mode: SshAuthMode,
    pub has_password: bool,
    pub has_private_key: bool,
    pub has_passphrase: bool,
    pub server_fingerprint: Option<String>,
    pub skip_host_key_check: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionProfile {
    pub id: i64,
    pub name: String,
    pub db_type: DbType,
    pub jdbc_url: String,
    pub username: String,
    pub environment: Environment,
    pub readonly: bool,
    #[serde(default)]
    pub driver_mode: DriverMode,
    pub group_name: Option<String>,
    pub tags: Vec<String>,
    pub default_schema: Option<String>,
    pub init_sql: Option<String>,
    pub description: Option<String>,
    pub ssh: SshTunnelSummary,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionRequest {
    pub name: String,
    pub db_type: DbType,
    pub jdbc_url: String,
    pub username: String,
    /// `None` or `PASSWORD_MASK` preserves existing stored password on update.
    pub password: Option<String>,
    pub environment: Environment,
    pub readonly: bool,
    #[serde(default)]
    pub driver_mode: DriverMode,
    pub group_name: Option<String>,
    pub tags: Option<String>,
    pub default_schema: Option<String>,
    pub init_sql: Option<String>,
    pub description: Option<String>,
    pub ssh: Option<SshTunnelConfig>,
}

/// Runtime readiness and tier metadata for a single `DbType`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DriverMatrixEntry {
    pub db_type: DbType,
    pub label: String,
    pub tier: DriverTier,
    pub native_builtin: bool,
    pub effective_mode: DriverMode,
    pub supported_modes: Vec<DriverMode>,
    pub status: DriverRuntimeStatus,
    pub external_agent_path: Option<String>,
    pub matched_jdbc_jars: Vec<String>,
    pub recommended_jar_hint: Option<String>,
    pub summary: String,
    pub action_hint: Option<String>,
}

/// Workspace-wide runtime overview of tiered drivers, external agents, and JDBC assets.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DriverRuntimeOverview {
    pub drivers_dir: String,
    pub agents_dir: String,
    pub jdbc_drivers_dir: String,
    pub java_bin: Option<String>,
    pub java_version: Option<String>,
    pub jdbc_agent_jar: Option<String>,
    pub jdbc_agent_ready: bool,
    pub installed_jdbc_jars: Vec<String>,
    pub installed_external_agents: Vec<String>,
    pub entries: Vec<DriverMatrixEntry>,
}

/// Typed cell value that distinguishes `NULL` from empty string `""`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(untagged)]
pub enum CellValue {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    String(String),
}

impl CellValue {
    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    pub fn as_display_string(&self) -> String {
        match self {
            Self::Null => String::new(),
            Self::Bool(b) => b.to_string(),
            Self::Int(n) => n.to_string(),
            Self::Float(n) => n.to_string(),
            Self::String(s) => s.clone(),
        }
    }
}

impl fmt::Display for CellValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Null => f.write_str("NULL"),
            Self::Bool(b) => write!(f, "{b}"),
            Self::Int(n) => write!(f, "{n}"),
            Self::Float(n) => write!(f, "{n}"),
            Self::String(s) => f.write_str(s),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ResultColumn {
    pub key: String,
    pub label: String,
    pub type_name: Option<String>,
    pub nullable: bool,
    pub source_table: Option<String>,
    pub source_column: Option<String>,
    pub editable: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CompilationError {
    pub line: i32,
    pub position: i32,
    pub text: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SqlResult {
    pub columns: Vec<ResultColumn>,
    pub rows: Vec<Vec<CellValue>>,
    pub row_locators: Vec<Option<String>>,
    pub affected_rows: i64,
    pub elapsed_ms: u64,
    pub has_more: bool,
    pub offset: usize,
    pub page_size: usize,
    pub pageable: bool,
    pub editable: bool,
    pub edit_schema: Option<String>,
    pub edit_table: Option<String>,
    pub warnings: Vec<String>,
    pub compilation_errors: Vec<CompilationError>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TableFilterRule {
    pub column: String,
    pub operator: FilterOperator,
    pub value: Option<String>,
    pub second_value: Option<String>,
    #[serde(default)]
    pub values: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TableSortRule {
    pub column: String,
    pub direction: SortDirection,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct TableQuery {
    #[serde(default)]
    pub filters: Vec<TableFilterRule>,
    #[serde(default)]
    pub sorts: Vec<TableSortRule>,
    #[serde(default)]
    pub filter_logic: FilterLogic,
}

impl TableQuery {
    pub fn rule_count(&self) -> usize {
        self.filters.len() + self.sorts.len()
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ColumnInfo {
    pub name: String,
    pub type_name: String,
    pub column_size: Option<i32>,
    pub decimal_digits: Option<i32>,
    pub nullable: bool,
    pub default_value: Option<String>,
    pub primary_key: bool,
    pub auto_increment: bool,
    pub remarks: Option<String>,
    pub extra: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct IndexInfo {
    pub name: String,
    pub unique: bool,
    pub columns: Vec<String>,
    pub index_type: Option<String>,
    pub primary_key_backing: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForeignKeyInfo {
    pub name: Option<String>,
    pub column: String,
    pub referenced_schema: Option<String>,
    pub referenced_table: String,
    pub referenced_column: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ObjectDetail {
    pub schema_name: Option<String>,
    pub name: String,
    pub object_type: String,
    pub remarks: Option<String>,
    pub columns: Vec<ColumnInfo>,
    pub primary_keys: Vec<String>,
    pub indexes: Vec<IndexInfo>,
    pub foreign_keys: Vec<ForeignKeyInfo>,
    pub incoming_foreign_keys: Vec<ForeignKeyInfo>,
    pub structure_version: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TablePage {
    pub schema_name: Option<String>,
    pub table_name: String,
    pub columns: Vec<ColumnInfo>,
    pub rows: Vec<Vec<CellValue>>,
    pub row_locators: Vec<Option<String>>,
    pub primary_keys: Vec<String>,
    pub editable: bool,
    pub edit_disabled_reason: Option<String>,
    pub next_cursor: Option<String>,
    pub prev_cursor: Option<String>,
    pub has_more: bool,
    pub elapsed_ms: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ColumnDesign {
    pub original_name: Option<String>,
    pub name: String,
    pub type_name: String,
    pub nullable: bool,
    pub default_value: Option<String>,
    pub primary_key: bool,
    pub auto_increment: bool,
    /// `None` means "do not modify comment"; `Some("")` means "clear comment".
    pub remarks: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct IndexDesign {
    pub original_name: Option<String>,
    pub name: String,
    pub unique: bool,
    pub columns: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TableDesignRequest {
    pub schema_name: Option<String>,
    pub table_name: String,
    pub columns: Vec<ColumnDesign>,
    pub indexes: Vec<IndexDesign>,
    pub expected_structure_version: Option<String>,
    pub production_confirmation: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiagramKeyColumn {
    pub name: String,
    pub type_name: Option<String>,
    pub primary_key: bool,
    pub foreign_key: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiagramTable {
    pub name: String,
    pub schema_name: String,
    pub key_columns: Vec<DiagramKeyColumn>,
    pub column_count: usize,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiagramRelation {
    pub constraint_name: Option<String>,
    pub from_table: String,
    pub from_column: String,
    pub to_table: String,
    pub to_column: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SchemaDiagram {
    pub schema_name: Option<String>,
    pub tables: Vec<DiagramTable>,
    pub relations: Vec<DiagramRelation>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseSession {
    pub session_id: Option<String>,
    pub user: Option<String>,
    pub host: Option<String>,
    pub database: Option<String>,
    pub state: Option<String>,
    pub command: Option<String>,
    pub duration_seconds: Option<i64>,
    pub sql: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SessionBlock {
    pub blocked_session_id: String,
    pub blocking_session_id: String,
    pub wait_object: Option<String>,
    pub wait_seconds: Option<i64>,
    pub blocked_sql: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseSessionPage {
    pub supported: bool,
    pub can_kill: bool,
    pub sessions: Vec<DatabaseSession>,
    pub message: Option<String>,
    pub blocking_supported: bool,
    pub blocks: Vec<SessionBlock>,
    pub blocking_message: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BackupTask {
    pub id: i64,
    pub name: String,
    pub connection_id: i64,
    pub scope: String,
    pub schema_name: Option<String>,
    pub table_name: Option<String>,
    pub table_names: Vec<String>,
    pub backup_method: String,
    pub tool_path: Option<String>,
    pub extra_args: Option<String>,
    pub native_connect_name: Option<String>,
    pub cron: Option<String>,
    pub schedule_zone: Option<String>,
    pub retention_count: Option<i32>,
    pub storage_profile_id: Option<i64>,
    pub remote_path: Option<String>,
    pub enabled: bool,
    pub last_status: Option<String>,
    pub last_message: Option<String>,
    pub last_file_path: Option<String>,
    pub last_file_size: Option<i64>,
    pub last_run_at: Option<String>,
    pub created_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MigrationOptions {
    pub identifier_case_policy: String,
    pub conflict_mode: String,
    pub include_data: bool,
    pub include_indexes: bool,
    pub include_foreign_keys: bool,
    pub include_check_constraints: bool,
    pub include_comments: bool,
    pub include_sequences: bool,
    pub include_program_objects: bool,
    pub create_target_schema_if_missing: bool,
    pub case_sensitive_collation: bool,
    pub timezone_policy: String,
    pub empty_string_to_oracle_policy: String,
    pub pg_nul_byte_policy: String,
    pub unbounded_number_precision: i32,
    pub unbounded_number_scale: i32,
    pub use_oracle_scn_snapshot: bool,
    pub verify_after_migration: bool,
    pub verify_level: String,
    pub concurrency: usize,
    pub selected_tables: Vec<String>,
    pub selected_program_objects: Vec<String>,
    pub column_type_overrides: HashMap<String, String>,
    pub program_object_overrides: HashMap<String, String>,
    pub table_name_mapping: HashMap<String, String>,
    pub storage_profile_id: Option<i64>,
    pub artifact_name: Option<String>,
}

impl Default for MigrationOptions {
    fn default() -> Self {
        Self {
            identifier_case_policy: "PRESERVE".into(),
            conflict_mode: "FAIL".into(),
            include_data: true,
            include_indexes: true,
            include_foreign_keys: true,
            include_check_constraints: true,
            include_comments: true,
            include_sequences: true,
            include_program_objects: false,
            create_target_schema_if_missing: true,
            case_sensitive_collation: true,
            timezone_policy: "UTC".into(),
            empty_string_to_oracle_policy: "FAIL".into(),
            pg_nul_byte_policy: "FAIL".into(),
            unbounded_number_precision: 38,
            unbounded_number_scale: 10,
            use_oracle_scn_snapshot: true,
            verify_after_migration: true,
            verify_level: "L3_FULL_HASH".into(),
            concurrency: 4,
            selected_tables: Vec::new(),
            selected_program_objects: Vec::new(),
            column_type_overrides: HashMap::new(),
            program_object_overrides: HashMap::new(),
            table_name_mapping: HashMap::new(),
            storage_profile_id: None,
            artifact_name: None,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AuditLogEntry {
    pub id: i64,
    pub actor: String,
    pub action: String,
    pub connection_id: Option<i64>,
    pub target: Option<String>,
    pub detail: Option<String>,
    pub remote_address: Option<String>,
    pub forwarded_for: Option<String>,
    pub user_agent: Option<String>,
    pub request_id: Option<String>,
    pub prev_hash: Option<String>,
    pub event_hash: Option<String>,
    pub created_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TableRelationPair {
    pub left_table: String,
    pub left_column: String,
    pub right_table: String,
    pub right_column: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MinedTableRelation {
    pub left_table: String,
    pub left_column: String,
    pub right_table: String,
    pub right_column: String,
    pub hits: usize,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum StatusKind {
    Info,
    Success,
    Loading,
    Error,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceStatus {
    pub kind: StatusKind,
    pub text: String,
    pub detail: Option<String>,
}
