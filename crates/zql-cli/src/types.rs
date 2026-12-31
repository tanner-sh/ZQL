use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt;

use crate::errors::{CliError, CliResult};
use crate::i18n;

/// CLI structured output format.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OutputFormat {
    Table,
    Json,
    Ndjson,
    Csv,
    Markdown,
}

impl OutputFormat {
    pub fn parse(raw: &str) -> CliResult<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "table" => Ok(Self::Table),
            "json" => Ok(Self::Json),
            "ndjson" => Ok(Self::Ndjson),
            "csv" => Ok(Self::Csv),
            "markdown" | "md" => Ok(Self::Markdown),
            other => Err(CliError::usage(
                "INVALID_FORMAT",
                i18n::format_invalid_output_format(other),
            )),
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Table => "table",
            Self::Json => "json",
            Self::Ndjson => "ndjson",
            Self::Csv => "csv",
            Self::Markdown => "markdown",
        }
    }

    /// Returns `true` for human-facing formats (`table`, `markdown`) whose headings and labels
    /// follow the active CLI locale, as opposed to machine formats (`json`, `ndjson`, `csv`).
    pub const fn is_human(self) -> bool {
        matches!(self, Self::Table | Self::Markdown)
    }
}

impl fmt::Display for OutputFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Supported export formats (all 6 ZQL formats).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CliExportFormat {
    Csv,
    Json,
    Sql,
    Xml,
    Markdown,
    Xlsx,
}

impl CliExportFormat {
    pub fn parse(raw: &str) -> CliResult<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "csv" => Ok(Self::Csv),
            "json" => Ok(Self::Json),
            "sql" => Ok(Self::Sql),
            "xml" => Ok(Self::Xml),
            "markdown" | "md" => Ok(Self::Markdown),
            "xlsx" => Ok(Self::Xlsx),
            other => Err(CliError::usage(
                "INVALID_EXPORT_FORMAT",
                i18n::format_invalid_export_format(other),
            )),
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Json => "json",
            Self::Sql => "sql",
            Self::Xml => "xml",
            Self::Markdown => "markdown",
            Self::Xlsx => "xlsx",
        }
    }

    pub const fn accepted_media_types(self) -> &'static [&'static str] {
        match self {
            Self::Csv => &["text/csv", "application/octet-stream"],
            Self::Json => &["application/json", "application/octet-stream"],
            Self::Sql => &[
                "text/plain",
                "application/sql",
                "text/sql",
                "application/octet-stream",
            ],
            Self::Xml => &["application/xml", "text/xml", "application/octet-stream"],
            Self::Markdown => &["text/markdown", "text/plain", "application/octet-stream"],
            Self::Xlsx => &[
                "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
                "application/octet-stream",
            ],
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProfileBasicAuth {
    pub username: String,
    pub password_env: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProfileConfig {
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub basic_auth: Option<ProfileBasicAuth>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ca_file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cert_file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_mode: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProfilesFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_profile: Option<String>,
    #[serde(default)]
    pub profiles: BTreeMap<String, ProfileConfig>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InstanceSource {
    Profile,
    Flag,
    Env,
    Desktop,
}

impl InstanceSource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Profile => "profile",
            Self::Flag => "flag",
            Self::Env => "env",
            Self::Desktop => "desktop",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedInstance {
    pub label: String,
    pub url: String,
    pub token: Option<String>,
    pub headers: BTreeMap<String, String>,
    pub basic_auth: Option<ProfileBasicAuth>,
    pub ca_file: Option<String>,
    pub cert_file: Option<String>,
    pub key_file: Option<String>,
    pub source: InstanceSource,
}

// ---------------------------------------------------------------------------
// API JSON DTOs (tolerant deserialization for Rust zql-server & backend)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemInfoDto {
    #[serde(default = "default_product")]
    pub product: String,
    pub version: String,
    pub api_version: u32,
    pub mode: String,
    #[serde(default = "default_auth_mode")]
    pub auth_mode: String,
}

fn default_product() -> String {
    "ZQL".to_string()
}

fn default_auth_mode() -> String {
    "DISABLED".to_string()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WhoAmIDto {
    #[serde(default)]
    pub authenticated: bool,
    #[serde(default)]
    pub auth_type: String,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub token_id: Option<String>,
    #[serde(default)]
    pub token_name: Option<String>,
    #[serde(default)]
    pub connection_scope: Option<String>,
    #[serde(default)]
    pub allowed_connection_ids: Option<Vec<i64>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionDto {
    pub id: i64,
    pub name: String,
    pub db_type: String,
    pub environment: String,
    pub jdbc_url: String,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub readonly: bool,
    #[serde(default)]
    pub default_schema: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseServerInfoDto {
    #[serde(default)]
    pub product: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub product_name: Option<String>,
    #[serde(default)]
    pub product_version: Option<String>,
    #[serde(default)]
    pub driver_name: Option<String>,
    #[serde(default)]
    pub driver_version: Option<String>,
    #[serde(default)]
    pub database_name: Option<String>,
    #[serde(default)]
    pub current_schema: Option<String>,
    #[serde(default)]
    pub current_user: Option<String>,
    #[serde(default)]
    pub charset: Option<String>,
    #[serde(default)]
    pub time_zone: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionTestStepDto {
    #[serde(default)]
    pub stage: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub ok: Option<bool>,
    #[serde(default)]
    pub elapsed_ms: Option<u64>,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionTestResponseDto {
    pub ok: bool,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub steps: Vec<ConnectionTestStepDto>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResultColumnDto {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub type_name: Option<String>,
}

impl ResultColumnDto {
    pub fn display_header(&self) -> String {
        self.label
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| self.name.as_deref().filter(|s| !s.is_empty()))
            .or_else(|| self.key.as_deref().filter(|s| !s.is_empty()))
            .unwrap_or("col")
            .to_string()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExplainInsightDto {
    #[serde(default)]
    pub severity: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub detail: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SqlResultDto {
    #[serde(default)]
    pub columns: Vec<ResultColumnDto>,
    #[serde(default)]
    pub rows: Vec<Vec<Value>>,
    #[serde(default)]
    pub affected_rows: i64,
    #[serde(default)]
    pub elapsed_ms: u64,
    #[serde(default)]
    pub result_set: Option<bool>,
    #[serde(default)]
    pub max_rows: Option<usize>,
    #[serde(default)]
    pub truncated: Option<bool>,
    #[serde(default)]
    pub has_more: Option<bool>,
    #[serde(default)]
    pub truncation_reason: Option<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub insights: Option<Vec<ExplainInsightDto>>,
}

impl SqlResultDto {
    pub fn is_result_set(&self) -> bool {
        self.result_set.unwrap_or(!self.columns.is_empty())
    }

    pub fn is_truncated(&self) -> bool {
        self.truncated.unwrap_or(false) || self.has_more.unwrap_or(false)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SqlStatementResultDto {
    pub index: usize,
    pub status: String,
    #[serde(default)]
    pub error_message: Option<String>,
    pub result: SqlResultDto,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SqlScriptResultDto {
    pub status: String,
    #[serde(default)]
    pub elapsed_ms: u64,
    #[serde(default)]
    pub executed_count: usize,
    #[serde(default)]
    pub results: Vec<SqlStatementResultDto>,
    #[serde(default)]
    pub transaction_message: Option<String>,
    #[serde(default)]
    pub notices: Vec<String>,
    #[serde(default)]
    pub transaction: Option<SqlTransactionDto>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SqlTransactionDto {
    pub id: String,
    pub connection_id: i64,
    #[serde(default)]
    pub schema_name: Option<String>,
    #[serde(default)]
    pub started_at: String,
    #[serde(default)]
    pub last_used_at: String,
    #[serde(default)]
    pub statement_count: u64,
    #[serde(default)]
    pub idle_timeout_seconds: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveTransactionResponseDto {
    #[serde(default)]
    pub transaction: Option<SqlTransactionDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawSqlFileTaskDto {
    id: i64,
    status: String,
    #[serde(default)]
    phase: Option<String>,
    #[serde(default)]
    statement_total: Option<i64>,
    #[serde(default)]
    statement_current: Option<i64>,
    #[serde(default)]
    statement_done: Option<i64>,
    #[serde(default)]
    success_count: i64,
    #[serde(default)]
    failed_count: i64,
    #[serde(default)]
    message: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", from = "RawSqlFileTaskDto")]
pub struct SqlFileTaskDto {
    pub id: i64,
    pub status: String,
    #[serde(default)]
    pub phase: Option<String>,
    #[serde(default)]
    pub statement_total: Option<i64>,
    #[serde(default)]
    pub statement_current: i64,
    #[serde(default)]
    pub success_count: i64,
    #[serde(default)]
    pub failed_count: i64,
    #[serde(default)]
    pub message: Option<String>,
}

impl From<RawSqlFileTaskDto> for SqlFileTaskDto {
    fn from(raw: RawSqlFileTaskDto) -> Self {
        Self {
            id: raw.id,
            status: raw.status,
            phase: raw.phase,
            statement_total: raw.statement_total,
            statement_current: raw.statement_current.or(raw.statement_done).unwrap_or(0),
            success_count: raw.success_count,
            failed_count: raw.failed_count,
            message: raw.message,
        }
    }
}

impl SqlFileTaskDto {
    pub fn is_unsuccessful(&self) -> bool {
        matches!(
            self.status.to_ascii_uppercase().as_str(),
            "FAILED" | "CANCELLED" | "PARTIAL_SUCCESS"
        )
    }

    pub fn is_terminal(&self) -> bool {
        matches!(
            self.status.to_ascii_uppercase().as_str(),
            "SUCCESS" | "COMPLETED" | "FAILED" | "CANCELLED" | "PARTIAL_SUCCESS"
        )
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawMetadataObjectItemDto {
    #[serde(default)]
    schema_name: Option<String>,
    name: String,
    #[serde(default, rename = "type")]
    r#type: Option<String>,
    #[serde(default)]
    object_type: Option<String>,
    #[serde(default)]
    remarks: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", from = "RawMetadataObjectItemDto")]
pub struct MetadataObjectItemDto {
    #[serde(default)]
    pub schema_name: Option<String>,
    pub name: String,
    #[serde(default)]
    pub r#type: String,
    #[serde(default)]
    pub remarks: Option<String>,
}

impl From<RawMetadataObjectItemDto> for MetadataObjectItemDto {
    fn from(raw: RawMetadataObjectItemDto) -> Self {
        Self {
            schema_name: raw.schema_name,
            name: raw.name,
            r#type: raw
                .r#type
                .filter(|s| !s.is_empty())
                .or(raw.object_type)
                .unwrap_or_default(),
            remarks: raw.remarks,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetadataResponseDto {
    #[serde(default)]
    pub db_type: Option<String>,
    #[serde(default)]
    pub current_schema: Option<String>,
    #[serde(default)]
    pub schemas: Option<Vec<String>>,
    #[serde(default)]
    pub catalogs: Option<Vec<String>>,
    #[serde(default)]
    pub namespaces: Option<Vec<String>>,
    #[serde(default)]
    pub objects: Vec<MetadataObjectItemDto>,
    #[serde(default)]
    pub total_objects: Option<usize>,
    #[serde(default)]
    pub page: Option<usize>,
    #[serde(default)]
    pub page_size: Option<usize>,
    #[serde(default)]
    pub has_more: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObjectColumnDto {
    pub name: String,
    #[serde(default)]
    pub type_name: Option<String>,
    #[serde(default, rename = "type")]
    pub col_type: Option<String>,
    #[serde(default)]
    pub nullable: Option<bool>,
    #[serde(default)]
    pub default_value: Option<String>,
    #[serde(default)]
    pub primary_key: Option<bool>,
    #[serde(default)]
    pub remarks: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObjectIndexDto {
    pub name: String,
    #[serde(default)]
    pub unique: bool,
    #[serde(default)]
    pub columns: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawObjectDetailDto {
    #[serde(default)]
    schema_name: Option<String>,
    name: String,
    #[serde(default)]
    object_type: Option<String>,
    #[serde(default, rename = "type")]
    legacy_type: Option<String>,
    #[serde(default)]
    columns: Vec<ObjectColumnDto>,
    #[serde(default)]
    indexes: Vec<ObjectIndexDto>,
    #[serde(default)]
    primary_keys: Vec<String>,
    #[serde(default)]
    remarks: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", from = "RawObjectDetailDto")]
pub struct ObjectDetailDto {
    #[serde(default)]
    pub schema_name: Option<String>,
    pub name: String,
    #[serde(default)]
    pub object_type: String,
    #[serde(default)]
    pub columns: Vec<ObjectColumnDto>,
    #[serde(default)]
    pub indexes: Vec<ObjectIndexDto>,
    #[serde(default)]
    pub primary_keys: Vec<String>,
    #[serde(default)]
    pub remarks: Option<String>,
}

impl From<RawObjectDetailDto> for ObjectDetailDto {
    fn from(raw: RawObjectDetailDto) -> Self {
        Self {
            schema_name: raw.schema_name,
            name: raw.name,
            object_type: raw
                .object_type
                .filter(|s| !s.is_empty())
                .or(raw.legacy_type)
                .unwrap_or_default(),
            columns: raw.columns,
            indexes: raw.indexes,
            primary_keys: raw.primary_keys,
            remarks: raw.remarks,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObjectDdlResponseDto {
    pub ddl: String,
    #[serde(default)]
    pub source: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObjectSearchItemDto {
    #[serde(default)]
    pub schema_name: Option<String>,
    pub name: String,
    #[serde(default, rename = "type")]
    pub item_type: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub column_name: Option<String>,
    #[serde(default)]
    pub remarks: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObjectSearchResponseDto {
    #[serde(default)]
    pub hits: Option<Vec<ObjectSearchItemDto>>,
    #[serde(default)]
    pub items: Option<Vec<ObjectSearchItemDto>>,
    #[serde(default)]
    pub results: Option<Vec<ObjectSearchItemDto>>,
    #[serde(default)]
    pub objects: Option<Vec<ObjectSearchItemDto>>,
}

impl ObjectSearchResponseDto {
    pub fn into_items(self) -> Vec<ObjectSearchItemDto> {
        self.hits
            .or(self.items)
            .or(self.results)
            .or(self.objects)
            .unwrap_or_default()
    }
}

// ---------------------------------------------------------------------------
// Schema Diff, Data Diff, Schema Snapshot & SQL Format DTOs
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffSummaryDto {
    #[serde(default)]
    pub only_in_source: usize,
    #[serde(default)]
    pub only_in_target: usize,
    #[serde(default)]
    pub different: usize,
    #[serde(default)]
    pub identical: usize,
}

impl DiffSummaryDto {
    pub const fn total_changes(&self) -> usize {
        self.only_in_source + self.only_in_target + self.different
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableDiffItemDto {
    pub table_name: String,
    /// `ADDED`, `REMOVED`, `MODIFIED`, or `IDENTICAL`
    pub status: String,
    #[serde(default)]
    pub column_diffs: Vec<String>,
    #[serde(default)]
    pub index_diffs: Vec<String>,
    #[serde(default)]
    pub ddl_statements: Vec<String>,
}

impl TableDiffItemDto {
    pub fn is_identical(&self) -> bool {
        self.status.eq_ignore_ascii_case("IDENTICAL")
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaDiffResponseDto {
    #[serde(default)]
    pub added_tables: usize,
    #[serde(default)]
    pub removed_tables: usize,
    #[serde(default)]
    pub modified_tables: usize,
    #[serde(default)]
    pub identical_tables: usize,
    #[serde(default)]
    pub items: Vec<TableDiffItemDto>,
    #[serde(default)]
    pub migration_script: String,
    #[serde(default)]
    pub warnings: Vec<String>,
}

impl SchemaDiffResponseDto {
    pub fn total_changes(&self) -> usize {
        let count_sum = self.added_tables + self.removed_tables + self.modified_tables;
        if count_sum > 0 {
            count_sum
        } else {
            self.items.iter().filter(|i| !i.is_identical()).count()
        }
    }

    pub fn has_drift(&self) -> bool {
        self.total_changes() > 0
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataDiffEndpointDto {
    #[serde(default)]
    pub connection_id: Option<i64>,
    #[serde(default)]
    pub connection_name: Option<String>,
    #[serde(default)]
    pub db_type: Option<String>,
    #[serde(default)]
    pub schema_name: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataDiffRowDto {
    #[serde(default)]
    pub key: Vec<Value>,
    #[serde(default)]
    pub columns: Vec<String>,
    /// `ONLY_IN_SOURCE`, `ONLY_IN_TARGET`, or `DIFFERENT`
    #[serde(default)]
    pub change: String,
    #[serde(default)]
    pub source_values: Vec<Value>,
    #[serde(default)]
    pub target_values: Vec<Value>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataDiffResponseDto {
    #[serde(default)]
    pub source: Option<DataDiffEndpointDto>,
    #[serde(default)]
    pub target: Option<DataDiffEndpointDto>,
    #[serde(default)]
    pub source_table: String,
    #[serde(default)]
    pub target_table: String,
    #[serde(default)]
    pub key_columns: Vec<String>,
    #[serde(default)]
    pub columns: Vec<String>,
    #[serde(default)]
    pub summary: DiffSummaryDto,
    #[serde(default)]
    pub rows: Vec<DataDiffRowDto>,
    #[serde(default)]
    pub script: Vec<String>,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub warnings: Vec<String>,
}

impl DataDiffResponseDto {
    pub fn total_changes(&self) -> usize {
        let count_sum = self.summary.total_changes();
        if count_sum > 0 {
            count_sum
        } else {
            self.rows.len()
        }
    }

    pub fn has_drift(&self) -> bool {
        self.total_changes() > 0
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaSnapshotSummaryDto {
    pub id: i64,
    pub connection_id: i64,
    #[serde(default)]
    pub schema_name: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub table_count: i64,
    #[serde(default)]
    pub checksum: String,
    #[serde(default)]
    pub captured_by: String,
    #[serde(default)]
    pub captured_at: String,
    #[serde(default)]
    pub last_seen_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaSnapshotCaptureResponseDto {
    pub snapshot: SchemaSnapshotSummaryDto,
    #[serde(default)]
    pub changed: bool,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaSnapshotDriftResponseDto {
    pub baseline: SchemaSnapshotSummaryDto,
    #[serde(default)]
    pub target: Option<SchemaSnapshotSummaryDto>,
    #[serde(default)]
    pub target_label: String,
    #[serde(default)]
    pub summary: DiffSummaryDto,
    #[serde(default)]
    pub tables: Vec<TableDiffItemDto>,
    #[serde(default)]
    pub audit_events: Vec<Value>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

impl SchemaSnapshotDriftResponseDto {
    pub fn total_changes(&self) -> usize {
        let count_sum = self.summary.total_changes();
        if count_sum > 0 {
            count_sum
        } else {
            self.tables.iter().filter(|i| !i.is_identical()).count()
        }
    }

    pub fn has_drift(&self) -> bool {
        self.total_changes() > 0
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SqlFormatResponseDto {
    pub sql: String,
}
