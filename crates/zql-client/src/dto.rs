//! 客户端统一 DTO 重导出与跨端请求/结果组合类型。

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub use zql_core::driver_artifacts::*;
pub use zql_core::dto::*;
pub use zql_core::preferences::*;
pub use zql_core::{
    AuditLogEntry, AuthMode, BackupTask, CanonicalTypeKind, CellRows, CellValue, ColumnDesign,
    ColumnInfo, CompilationError, ConnectionPermission, ConnectionProfile, ConnectionRequest,
    DatabaseSession, DatabaseSessionPage, DbType, DialectCapabilities, DriverComponentKind,
    DriverComponentSpec, DriverComponentState, DriverComponentStatus, DriverMatrixEntry,
    DriverMode, DriverRuntimeOverview, DriverRuntimeStatus, DriverTier, Environment, ErrorCode,
    ExportFormat, ExtraResultSet, ForeignKeyInfo, ImportConflictMode, IndexDesign, IndexInfo,
    JavaRuntimeSource, McpAccessLevel, MigrationConflictMode, MultiSqlResult, NamespaceKind,
    ObjectDetail, RestoreConflictMode, ResultColumn, RoutineParameterMeta, RoutineParameterMode,
    SchemaObjectCapability, SchemaObjectKind, SchemaObjectOperation, ScriptEofAction,
    ScriptTransactionMode, ServerMode, SessionBlock, SqlFormatOptions, SqlResult, SshAuthMode,
    SshTunnelConfig, SshTunnelSummary, StatementKind, TableDesignRequest, TableFilterRule,
    TablePage, TableQuery, TableSortRule, ZqlError, ZqlResult,
};

/// Paginated object listing query parameters for [`crate::MetadataApi::objects_page`].
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ObjectPageQuery {
    pub schema_name: Option<String>,
    pub object_type: Option<String>,
    pub keyword: Option<String>,
    #[serde(default)]
    pub page: usize,
    #[serde(default = "default_object_page_size")]
    pub page_size: usize,
}

fn default_object_page_size() -> usize {
    100
}

/// Object search query parameters for [`crate::MetadataApi::search_objects`].
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ObjectSearchQuery {
    pub schema_name: Option<String>,
    pub keyword: String,
    #[serde(default = "default_search_limit")]
    pub limit: usize,
}

fn default_search_limit() -> usize {
    50
}

/// Unified file input across desktop (zero-copy local path) and Web (in-memory uploaded bytes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileSource {
    LocalPath(PathBuf),
    Bytes { file_name: String, bytes: Vec<u8> },
}

impl FileSource {
    pub fn file_name(&self) -> String {
        match self {
            Self::LocalPath(p) => p
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("upload.bin")
                .to_string(),
            Self::Bytes { file_name, .. } => file_name.clone(),
        }
    }
}

/// Outcome of a query or table export operation.
#[derive(Clone, Debug)]
pub enum ExportOutcome {
    /// Desktop streamed export written atomically to a local destination path.
    SavedToFile {
        path: PathBuf,
        summary: FileExportSummary,
    },
    /// In-memory export artifact returned for browser download or programmatic consumption.
    Artifact(ExportArtifact),
}

/// Payload for submitting a background SQL script execution (inline text rather than an already-uploaded file).
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct ScriptSubmitRequest {
    pub connection_id: i64,
    pub schema_name: Option<String>,
    pub script: String,
    pub file_name: Option<String>,
    pub delimiter: Option<String>,
    #[serde(default)]
    pub transaction_mode: ScriptTransactionMode,
    #[serde(default)]
    pub end_of_file_action: ScriptEofAction,
    pub production_confirmation: Option<String>,
    #[serde(default)]
    pub unscoped_mutation_confirmed: bool,
}

/// Upload type for [`crate::TableDataApi::upload_import_file`].
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ImportUploadKind {
    Csv,
    Xlsx,
}

/// Binary file payload returned by backup, scheduled query run, or migration artifact downloads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DownloadedFile {
    pub file_name: String,
    pub content_type: String,
    pub bytes: Vec<u8>,
}

/// Optional parameters for [`crate::OpsApi::preflight_restore`].
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct RestorePreflightRequest {
    /// `"UPLOAD"` or `"BACKUP_HISTORY"`.
    pub source_kind: String,
    pub source_id: i64,
    pub target_connection_id: i64,
    pub source_db_type: Option<String>,
    pub file_format: Option<String>,
    pub namespace_mapping: Option<String>,
    pub conflict_mode: Option<RestoreConflictMode>,
}

/// Response returned when capturing a schema snapshot, carrying optional non-fatal warnings.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotCaptureOutcome {
    pub result: SchemaSnapshotCaptureResult,
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// Request payload for saving a scheduled schema snapshot target.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotTargetSaveRequest {
    pub connection_id: i64,
    pub schema_name: String,
    pub cron: String,
    pub schedule_zone: String,
    pub enabled: bool,
    pub keep_snapshots: i32,
}
