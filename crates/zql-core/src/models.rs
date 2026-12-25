use crate::enums::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;

pub const PASSWORD_MASK: &str = "******";

fn redact_opt(value: &Option<String>) -> Option<&'static str> {
    value.as_ref().map(|_| "<redacted>")
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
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

impl fmt::Debug for SshTunnelConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SshTunnelConfig")
            .field("enabled", &self.enabled)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field("auth_mode", &self.auth_mode)
            .field("password", &redact_opt(&self.password))
            .field("private_key", &redact_opt(&self.private_key))
            .field("passphrase", &redact_opt(&self.passphrase))
            .field("server_fingerprint", &self.server_fingerprint)
            .field("skip_host_key_check", &self.skip_host_key_check)
            .finish()
    }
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

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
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

impl fmt::Debug for ConnectionRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConnectionRequest")
            .field("name", &self.name)
            .field("db_type", &self.db_type)
            .field("jdbc_url", &redact_url_credentials(&self.jdbc_url))
            .field("username", &self.username)
            .field("password", &redact_opt(&self.password))
            .field("environment", &self.environment)
            .field("readonly", &self.readonly)
            .field("driver_mode", &self.driver_mode)
            .field("group_name", &self.group_name)
            .field("tags", &self.tags)
            .field("default_schema", &self.default_schema)
            .field("init_sql", &self.init_sql)
            .field("description", &self.description)
            .field("ssh", &self.ssh)
            .finish()
    }
}

/// Redact inline password components in connection URLs (e.g. `scheme://user:pass@host` or
/// `password=secret` query/semicolon parameters) before emitting in debug output.
fn redact_url_credentials(url: &str) -> String {
    let mut out = url.to_string();
    // 1. Redact `://user:pass@host` userinfo password
    if let Some(scheme_pos) = out.find("://") {
        let after = scheme_pos + 3;
        let authority_end = out[after..]
            .find(['/', '?', ';'])
            .map(|p| after + p)
            .unwrap_or(out.len());
        if let Some(at_rel) = out[after..authority_end].rfind('@') {
            let at_pos = after + at_rel;
            if let Some(colon_rel) = out[after..at_pos].find(':') {
                let pass_start = after + colon_rel + 1;
                out.replace_range(pass_start..at_pos, "<redacted>");
            }
        }
    }
    // 2. Redact `password=...` / `pwd=...` parameters delimited by `;`, `&`, or `?`
    let lower = out.to_ascii_lowercase();
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for key in ["password=", "pwd="] {
        let mut search_from = 0;
        while let Some(rel) = lower[search_from..].find(key) {
            let pos = search_from + rel;
            let at_boundary = pos == 0
                || matches!(
                    lower.as_bytes()[pos - 1],
                    b'?' | b'&' | b';' | b' '
                );
            let val_start = pos + key.len();
            if at_boundary && val_start <= out.len() {
                let val_end = out[val_start..]
                    .find([';', '&', ' '])
                    .map(|p| val_start + p)
                    .unwrap_or(out.len());
                if val_end > val_start {
                    ranges.push((val_start, val_end));
                }
            }
            search_from = val_start;
        }
    }
    ranges.sort_by_key(|a| std::cmp::Reverse(a.0));
    for (s, e) in ranges {
        out.replace_range(s..e, "<redacted>");
    }
    out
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

/// Signed registry entry describing one downloadable or importable component.
/// `manifest_signature` is retained for the signed-registry rollout. The current
/// local installer always requires and verifies `sha256`, and must not treat an
/// unsigned remote manifest as trusted.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DriverComponentSpec {
    pub component_id: String,
    pub version: String,
    pub kind: DriverComponentKind,
    pub url: Option<String>,
    pub sha256: String,
    pub license: Option<String>,
    pub db_types: Vec<DbType>,
    #[serde(default)]
    pub manifest_signature: Option<String>,
}

/// Local state of an installed component.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DriverComponentState {
    pub component_id: String,
    pub version: Option<String>,
    pub kind: DriverComponentKind,
    pub status: DriverComponentStatus,
    pub path: Option<String>,
    pub sha256: Option<String>,
    pub detail: Option<String>,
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

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct ResultColumn {
    pub key: String,
    pub label: String,
    pub type_name: Option<String>,
    pub nullable: bool,
    pub source_table: Option<String>,
    pub source_column: Option<String>,
    pub editable: bool,
    #[serde(default)]
    pub remarks: Option<String>,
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
    /// 主键列在 `columns` 中的名称与列下标；桌面端启用按需定位时用于仅对被编辑行即时签发 `RowLocator`。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edit_pk_columns: Vec<(String, usize)>,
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

fn default_true() -> bool {
    true
}

/// 存储过程/函数参数元数据（通过方言字典表或 JDBC `DatabaseMetaData` 自省获得）。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RoutineParameterMeta {
    pub name: String,
    #[serde(default)]
    pub mode: RoutineParameterMode,
    pub data_type: String,
    #[serde(default = "default_true")]
    pub nullable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_value: Option<String>,
    #[serde(default)]
    pub ordinal_position: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub specific_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remarks: Option<String>,
}

/// 附加结果集（用于多结果集查询、存储过程 `CALL`/`EXEC` 或 Oracle `SYS_REFCURSOR`）。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct ExtraResultSet {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub columns: Vec<ResultColumn>,
    pub rows: Vec<Vec<CellValue>>,
    #[serde(default)]
    pub affected_rows: i64,
    #[serde(default)]
    pub has_more: bool,
}

/// 兼容单结果集与多结果集的 SQL 执行响应包装器。
/// 序列化时将 `SqlResult` 全部字段扁平保留，并在存在附加结果集时附加 `extraResultSets`。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MultiSqlResult {
    #[serde(flatten)]
    pub primary: SqlResult,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_result_sets: Vec<ExtraResultSet>,
}

impl MultiSqlResult {
    pub fn new(primary: SqlResult) -> Self {
        Self {
            primary,
            extra_result_sets: Vec::new(),
        }
    }

    pub fn with_extra_result_sets(mut self, extra: Vec<ExtraResultSet>) -> Self {
        self.extra_result_sets = extra;
        self
    }

    pub fn total_result_set_count(&self) -> usize {
        let primary_has_set = !self.primary.columns.is_empty() || !self.primary.rows.is_empty();
        usize::from(primary_has_set) + self.extra_result_sets.len()
    }
}

impl From<SqlResult> for MultiSqlResult {
    fn from(primary: SqlResult) -> Self {
        Self::new(primary)
    }
}

/// Oracle / OceanBase-Oracle / 达梦表存储与分区参数摘要。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct OracleTableStorageInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    pub table_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tablespace_name: Option<String>,
    #[serde(default)]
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub num_rows: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocks: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partitioning_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subpartitioning_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partition_count: Option<i64>,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routine_parameter_meta_and_multi_sql_result_backwards_compat() {
        let param_json = r#"{"name":"p_id","mode":"INOUT","dataType":"BIGINT","defaultValue":"0","ordinalPosition":1}"#;
        let param: RoutineParameterMeta = serde_json::from_str(param_json).unwrap();
        assert_eq!(param.name, "p_id");
        assert_eq!(param.mode, RoutineParameterMode::InOut);
        assert!(param.nullable);
        assert_eq!(param.default_value.as_deref(), Some("0"));

        let base = SqlResult {
            columns: vec![ResultColumn {
                key: "id".into(),
                label: "id".into(),
                type_name: Some("INT".into()),
                nullable: false,
                source_table: None,
                source_column: None,
                editable: false,
                remarks: None,
            }],
            rows: vec![vec![CellValue::Int(1)]],
            row_locators: vec![None],
            edit_pk_columns: Vec::new(),
            affected_rows: 0,
            elapsed_ms: 5,
            has_more: false,
            offset: 0,
            page_size: 100,
            pageable: false,
            editable: false,
            edit_schema: None,
            edit_table: None,
            warnings: vec![],
            compilation_errors: vec![],
        };

        // 旧 SqlResult JSON 可直接反序列化为 MultiSqlResult
        let base_json = serde_json::to_string(&base).unwrap();
        let multi_from_legacy: MultiSqlResult = serde_json::from_str(&base_json).unwrap();
        assert!(multi_from_legacy.extra_result_sets.is_empty());
        assert_eq!(multi_from_legacy.total_result_set_count(), 1);

        // 带 extraResultSets 的 MultiSqlResult 也可被旧客户端按 SqlResult 反序列化
        let multi =
            MultiSqlResult::from(base.clone()).with_extra_result_sets(vec![ExtraResultSet {
                name: Some("cursor_1".into()),
                columns: base.columns.clone(),
                rows: vec![vec![CellValue::Int(2)]],
                affected_rows: 0,
                has_more: false,
            }]);
        assert_eq!(multi.total_result_set_count(), 2);
        let multi_json = serde_json::to_string(&multi).unwrap();
        assert!(multi_json.contains("\"extraResultSets\""));
        let downgraded: SqlResult = serde_json::from_str(&multi_json).unwrap();
        assert_eq!(downgraded, base);
    }

    #[test]
    fn p1_7_credential_structs_redact_secrets_in_debug() {
        let ssh = SshTunnelConfig {
            enabled: true,
            host: "bastion.internal".into(),
            port: 22,
            username: "ops".into(),
            auth_mode: SshAuthMode::PrivateKey,
            password: Some("ssh-secret-pw".into()),
            private_key: Some("-----BEGIN OPENSSH PRIVATE KEY-----\nTOPSECRET".into()),
            passphrase: Some("key-passphrase-123".into()),
            server_fingerprint: Some("SHA256:abc".into()),
            skip_host_key_check: false,
        };
        let ssh_dbg = format!("{ssh:?}");
        assert!(!ssh_dbg.contains("ssh-secret-pw"));
        assert!(!ssh_dbg.contains("TOPSECRET"));
        assert!(!ssh_dbg.contains("key-passphrase-123"));
        assert!(ssh_dbg.contains("<redacted>"));
        assert!(ssh_dbg.contains("bastion.internal"));

        let req = ConnectionRequest {
            name: "prod-pg".into(),
            db_type: DbType::PostgreSql,
            jdbc_url: "postgresql://admin:inline-url-pw@db.example:5432/app?password=qsecret".into(),
            username: "admin".into(),
            password: Some("db-super-secret".into()),
            environment: Environment::Prod,
            readonly: false,
            driver_mode: DriverMode::Auto,
            group_name: None,
            tags: None,
            default_schema: None,
            init_sql: None,
            description: None,
            ssh: Some(ssh),
        };
        let req_dbg = format!("{req:?}");
        assert!(!req_dbg.contains("db-super-secret"));
        assert!(!req_dbg.contains("inline-url-pw"));
        assert!(!req_dbg.contains("qsecret"));
        assert!(!req_dbg.contains("TOPSECRET"));
        assert!(req_dbg.contains("prod-pg"));
        assert!(req_dbg.contains("<redacted>"));
    }
}
